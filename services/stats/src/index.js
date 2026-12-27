// Daily GitHub repository counts and release downloads, stored in D1.
const GITHUB_PLATFORMS = { 'macos-arm64.zip': 'macos-arm64', 'windows-x64-setup.exe': 'windows-x64', 'macos-x86_64.zip': 'macos-x86_64', 'x86_64.AppImage': 'linux-x86_64',
  'macos-arm64-unsigned.zip': 'macos-arm64', 'macos-x86_64-unsigned.zip': 'macos-x86_64',
  'macos-arm64-unsigned.dmg': 'macos-arm64', 'macos-x86_64-unsigned.dmg': 'macos-x86_64' };

export default {
  async scheduled(_event, env, ctx) {
    ctx.waitUntil(collect(env));
  },
};

export async function collect(env, now = new Date()) {
  const yesterday = dayOf(new Date(now.getTime() - 86400e3));
  const started = now.toISOString();
  try {
    const rows = await github(env, yesterday);
    await env.DB.prepare("INSERT INTO runs (started_at, source, day, rows) VALUES (?, 'github', ?, ?)").bind(started, yesterday, rows).run();
  } catch (e) {
    await env.DB.prepare("INSERT INTO runs (started_at, source, day, error) VALUES (?, 'github', ?, ?)").bind(started, yesterday, String(e && e.stack || e).slice(0, 2000)).run();
  }
}

async function github(env, day) {
  const headers = { 'user-agent': 'otter-stats', accept: 'application/vnd.github+json' };
  if (env.GITHUB_TOKEN) headers.authorization = `Bearer ${env.GITHUB_TOKEN}`;
  const repo = await fetch(`https://api.github.com/repos/${env.GITHUB_REPO}`, { headers });
  if (!repo.ok) throw new Error(`github ${repo.status}: ${(await repo.text()).slice(0, 300)}`);
  const r0 = await repo.json();
  const rows = [['github.stars', '{}', r0.stargazers_count], ['github.forks', '{}', r0.forks_count],
    ['github.watchers', '{}', r0.subscribers_count], ['github.open_issues', '{}', r0.open_issues_count]];
  const assetDates = new Map();
  for (let page = 1; page < 10; page++) {
    const res = await fetch(`https://api.github.com/repos/${env.GITHUB_REPO}/releases?per_page=100&page=${page}`, { headers });
    if (!res.ok) throw new Error(`github ${res.status}: ${(await res.text()).slice(0, 300)}`);
    const releases = await res.json();
    for (const r of releases) {
      const published = Date.parse(r.published_at) || 0;
      for (const a of r.assets) {
        const p = Object.keys(GITHUB_PLATFORMS).find((s) => a.name.endsWith(s));
        if (p) {
          const dims = key({ platform: GITHUB_PLATFORMS[p], version: r.tag_name.replace(/^v/, ''), asset: a.name });
          rows.push(['github.downloads_total', dims, a.download_count]);
          assetDates.set(dims, { published, created: Date.parse(a.created_at) || 0 });
        }
      }
    }
    if (releases.length < 100) break;
  }
  // The day's increase, against the latest earlier snapshot of the same asset.
  const prev = await env.DB.prepare(`SELECT dims, value, collected_at FROM metrics m WHERE metric = 'github.downloads_total'
    AND day = (SELECT max(day) FROM metrics WHERE metric = 'github.downloads_total' AND day < ?)`).bind(day).all();
  const previousDay = await env.DB.prepare("SELECT max(day) AS d FROM metrics WHERE metric = 'github.downloads_total' AND day < ?").bind(day).first('d');
  const consecutive = previousDay && next(previousDay) === day;
  const before = new Map(prev.results.map((r) => [r.dims, r.value]));
  const previousAt = prev.results.reduce((at, r) => Math.max(at, Date.parse(r.collected_at)), -Infinity);
  const delta = new Map();
  for (const [metric, k, total] of rows) {
    if (metric !== 'github.downloads_total') continue;
    const d = JSON.parse(k);
    // Older assets newly recognized by the collector first establish a baseline.
    if (!consecutive || before.size === 0) continue;
    const { published, created } = assetDates.get(k);
    if (!before.has(k) && !(Math.max(published, created) >= previousAt)) continue;
    // A same-name upload has its own counter. An unexplained drop only resets the baseline.
    const baseline = created > previousAt ? 0 : (before.get(k) ?? 0);
    const k2 = key({ platform: d.platform, version: d.version });
    delta.set(k2, (delta.get(k2) || 0) + Math.max(0, total - baseline));
  }
  for (const [k, n] of delta) rows.push(['github.downloads', k, n]);
  return replace(env, day, 'github', rows);
}

// ---- D1 ----

/// The source's rows for the day, replaced as a whole: a rerun leaves no stale breakdowns.
async function replace(env, day, source, rows) {
  const at = new Date().toISOString();
  const stmts = [env.DB.prepare('DELETE FROM metrics WHERE day = ? AND source = ?').bind(day, source)];
  // Keep the delete and every chunk in one D1 transaction, even for large days.
  const insert = env.DB.prepare(`INSERT INTO metrics (day, metric, dims, value, source, collected_at)
    SELECT ?, json_extract(value, '$[0]'), json_extract(value, '$[1]'), json_extract(value, '$[2]'), ?, ?
    FROM json_each(?)`);
  for (let i = 0; i < rows.length; i += 500) stmts.push(insert.bind(day, source, at, JSON.stringify(rows.slice(i, i + 500))));
  await env.DB.batch(stmts);
  return rows.length;
}

/// Dimensions as JSON with sorted keys, so one breakdown always has one key.
export function key(o) {
  return JSON.stringify(Object.fromEntries(Object.keys(o).sort().map((k) => [k, o[k]])));
}

function dayOf(d) { return d.toISOString().slice(0, 10); }
function next(day) { return dayOf(new Date(new Date(`${day}T00:00:00Z`).getTime() + 86400e3)); }
