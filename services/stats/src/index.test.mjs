import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

const source = await readFile(new URL('./index.js', import.meta.url), 'utf8');
const { collect, key } = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);

test('missing days are retried after later days succeed', async () => {
  const runs = [], calls = [];
  for (const source of ['cloudflare', 'site']) {
    for (let d = new Date('2026-10-05'); d < new Date('2026-11-01'); d.setUTCDate(d.getUTCDate() + 1)) {
      runs.push({ source, day: d.toISOString().slice(0, 10) });
    }
  }
  const DB = {
    prepare(sql) {
      const statement = (args = []) => ({
        bind(...values) { return statement(values); },
        async first() { return runs.filter((r) => r.source === args[0] && !r.error).map((r) => r.day).sort().at(-1) || null; },
        async all() {
          const byDay = new Map();
          if (sql.includes('GROUP BY day')) for (const r of runs.filter((r) => r.source === args[0] && r.day >= args[1])) {
            const entry = byDay.get(r.day) ?? { day: r.day, attempts: 0, succeeded: 0 };
            entry.attempts++;
            if (!r.error) entry.succeeded = 1;
            byDay.set(r.day, entry);
          }
          return { results: [...byDay.values()] };
        },
        async run() {
          if (sql.startsWith('INSERT INTO runs')) runs.push({ source: args[1], day: args[2], error: sql.includes('error)') ? args[3] : null });
        },
      });
      return statement();
    },
    async batch() {},
  };
  const originalFetch = globalThis.fetch;
  const failing = new Set(['2026-11-01']);
  globalThis.fetch = async (url, options) => {
    if (!url.includes('graphql')) return { ok: true, json: async () => url.includes('/releases?') ? [] : {} };
    const { query, variables } = JSON.parse(options.body);
    const day = variables.from.slice(0, 10);
    const source = query.includes('clientRequestPath: "/"') ? 'site' : 'cloudflare';
    calls.push({ source, day });
    if (failing.has(day)) return { ok: false, status: 503, json: async () => ({ errors: ['temporary failure'] }) };
    return { ok: true, json: async () => ({ data: { viewer: { zones: [{ httpRequestsAdaptiveGroups: [] }] } } }) };
  };
  try {
    const now = new Date('2026-11-04T00:30:00Z');
    await collect({ DB, MAX_DAYS: 3 }, now);
    assert.deepEqual(calls.filter((c) => c.source === 'cloudflare').map((c) => c.day), ['2026-11-01', '2026-11-02', '2026-11-03']);
    calls.length = 0;
    failing.clear();
    await collect({ DB, MAX_DAYS: 3 }, now);
    assert.deepEqual(calls, [{ source: 'cloudflare', day: '2026-11-01' }, { source: 'site', day: '2026-11-01' }]);
    calls.length = 0;
    await collect({ DB, MAX_DAYS: 3 }, now);
    assert.deepEqual(calls, []);

    for (const day of ['2026-11-04', '2026-11-05', '2026-11-06']) failing.add(day);
    await collect({ DB, MAX_DAYS: 3 }, new Date('2026-11-07T00:30:00Z'));
    calls.length = 0;
    await collect({ DB, MAX_DAYS: 3 }, new Date('2026-11-10T00:30:00Z'));
    for (const source of ['cloudflare', 'site']) {
      assert.deepEqual(calls.filter((c) => c.source === source).map((c) => c.day), ['2026-11-07', '2026-11-08', '2026-11-09']);
    }
    calls.length = 0;
    failing.clear();
    await collect({ DB, MAX_DAYS: 3 }, new Date('2026-11-10T00:30:00Z'));
    assert.equal(calls.length, 6);
    assert.ok(calls.every((c) => ['2026-11-04', '2026-11-05', '2026-11-06'].includes(c.day)));
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('unsigned macOS packages count without attributing older downloads to today', async () => {
  const windows = 'otter-1.2.0-windows-x64-setup.exe';
  const arm = 'otter-1.2.0-macos-arm64-unsigned.zip';
  const intel = 'otter-1.2.0-macos-x86_64-unsigned.zip';
  const windowsDims = key({ platform: 'windows-x64', version: '1.2.0', asset: windows });
  let previousDay = '2026-11-25';
  let previous = [{ dims: windowsDims, value: 50, collected_at: '2026-11-26T00:30:00Z' }];
  let rows = [];
  const DB = {
    prepare(sql) {
      return { bind(...args) { return { sql, args,
        all: async () => ({ results: sql.includes('SELECT dims, value') ? previous : [] }),
        first: async () => previousDay,
        run: async () => {},
      }; } };
    },
    async batch(stmts) {
      for (const { args: [day, source, at, chunk] } of stmts.slice(1)) {
        for (const row of JSON.parse(chunk)) rows.push([day, ...row, source, at]);
      }
    },
  };
  const originalFetch = globalThis.fetch;
  let downloads = [70, 100, 20];
  globalThis.fetch = async url => ({
    ok: true,
    json: async () => url.includes('/releases?') ? [{ tag_name: 'v1.2.0', assets: [windows, arm, intel, arm + '.sha256'].map((name, i) => ({
      name, download_count: downloads[i] ?? 200, created_at: i === 2 ? '2026-11-26T12:00:00Z' : '2026-11-20T12:00:00Z',
    })) }] : { stargazers_count: 1, forks_count: 1, subscribers_count: 1, open_issues_count: 1 },
  });
  const metric = name => Object.fromEntries(rows.filter(row => row[1] === name).map(row => [JSON.parse(row[2]).platform, row[3]]));
  try {
    const env = { DB, MAX_DAYS: '0' };
    await collect(env, new Date('2026-11-27T00:30:00Z'));
    assert.deepEqual(metric('github.downloads_total'), { 'windows-x64': 70, 'macos-arm64': 100, 'macos-x86_64': 20 });
    assert.deepEqual(metric('github.downloads'), { 'windows-x64': 20, 'macos-x86_64': 20 });
    previous = rows.filter(row => row[1] === 'github.downloads_total').map(row => ({ dims: row[2], value: row[3], collected_at: row[5] }));
    previousDay = '2026-11-26';
    rows = [];
    downloads = [75, 108, 24];
    await collect(env, new Date('2026-11-28T00:30:00Z'));
    assert.deepEqual(metric('github.downloads'), { 'windows-x64': 5, 'macos-arm64': 8, 'macos-x86_64': 4 });
  } finally {
    globalThis.fetch = originalFetch;
  }
});

async function metricsDb(t) {
  const { DatabaseSync } = await import('node:sqlite');
  const db = new DatabaseSync(':memory:');
  t.after(() => db.close());
  db.exec(await readFile(new URL('../migrations/0001_metrics.sql', import.meta.url), 'utf8'));
  const DB = {
    prepare(sql) {
      const statement = db.prepare(sql);
      return { bind: (...args) => ({
        all: () => ({ results: statement.all(...args) }),
        first: column => statement.get(...args)[column],
        run: () => statement.run(...args),
      }) };
    },
    async batch(stmts) {
      db.exec('BEGIN');
      try {
        for (const s of stmts) s.run();
        db.exec('COMMIT');
      } catch (e) {
        db.exec('ROLLBACK');
        throw e;
      }
    },
  };
  return { db, DB };
}

test('reuploaded GitHub assets start fresh counters and an unexplained drop cannot cancel other downloads', async t => {
  const { db, DB } = await metricsDb(t);
  const assets = ['macos-arm64.zip', 'macos-arm64-unsigned.zip', 'windows-x64-setup.exe', 'x86_64.AppImage']
    .map(name => ({ name: 'otter-2-' + name, download_count: 100 }));
  t.mock.method(globalThis, 'fetch', async url => ({
    ok: true,
    json: async () => url.includes('/releases?') ? [{ tag_name: 'v2', assets }]
      : { stargazers_count: 1, forks_count: 1, subscribers_count: 1, open_issues_count: 1 },
  }));
  const run = day => collect({ DB, MAX_DAYS: '0' }, new Date(day));
  const delta = day => Object.fromEntries(db.prepare("SELECT dims, value FROM metrics WHERE day = ? AND metric = 'github.downloads'")
    .all(day).map(r => [JSON.parse(r.dims).platform, r.value]));
  await run('2026-11-02');
  db.exec("UPDATE metrics SET collected_at = '2026-11-02T00:30:00Z'");
  for (const i of [0, 2]) assets[i].created_at = '2026-11-02T11:00:00Z';
  // Replacements can already exceed the original total. Two arm64 files share a platform.
  [2, 105, 110, 3].forEach((value, i) => { assets[i].download_count = value; });
  await run('2026-11-03');
  assert.deepEqual(delta('2026-11-02'), { 'macos-arm64': 7, 'windows-x64': 110, 'linux-x86_64': 0 });
  db.exec("UPDATE metrics SET collected_at = '2026-11-03T00:30:00Z' WHERE day = '2026-11-02'");
  for (const asset of assets) asset.download_count++;
  await run('2026-11-04');
  assert.deepEqual(delta('2026-11-03'), { 'macos-arm64': 2, 'windows-x64': 1, 'linux-x86_64': 1 });
});

test('failed late chunk preserves the complete GitHub snapshot, retry and next-day baseline', async t => {
  const { db, DB } = await metricsDb(t);
  let total = 10;
  const assets = Array.from({ length: 500 }, (_, i) => ({ name: 'otter-' + i + '-macos-arm64.zip' }));
  t.mock.method(globalThis, 'fetch', async url => ({
    ok: true,
    json: async () => url.includes('/releases?')
      ? [{ tag_name: 'v2', assets: assets.map(a => ({ ...a, download_count: total })) }]
      : { stargazers_count: 1, forks_count: 1, subscribers_count: 1, open_issues_count: 1 },
  }));
  const run = day => collect({ DB, MAX_DAYS: '0' }, new Date(day));
  const snapshot = () => db.prepare("SELECT * FROM metrics WHERE day = '2026-11-01' ORDER BY metric, dims").all();
  await run('2026-11-02');
  const before = snapshot();
  assert.equal(before.length, 504);
  db.exec(`CREATE TRIGGER late_failure BEFORE INSERT ON metrics
    WHEN NEW.dims LIKE '%otter-499-%' BEGIN SELECT RAISE(ABORT, 'late failure'); END`);
  total = 20;
  await run('2026-11-02');
  assert.match(db.prepare('SELECT error FROM runs ORDER BY id DESC LIMIT 1').get().error, /late failure/);
  assert.deepEqual(snapshot(), before);
  db.exec('DROP TRIGGER late_failure');
  total = 12;
  await run('2026-11-02');
  assert.equal(snapshot().filter(r => r.metric === 'github.downloads_total' && r.value === 12).length, 500);
  total = 15;
  await run('2026-11-03');
  assert.equal(db.prepare("SELECT value FROM metrics WHERE day = '2026-11-02' AND metric = 'github.downloads'").get().value, 1500);
});
