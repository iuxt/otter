# otter-stats

A Cloudflare Worker that runs once a day (00:30 UTC) and stores Otter's statistics in the D1 database `otter-stats`. It has no routes and serves no requests: downloads never pass through it. It reads what Cloudflare and GitHub already count and keeps daily aggregates, which those services don't keep for long (Cloudflare's per-path analytics: 31 days; GitHub: a running total only). No IP addresses are stored.

## What it records

Every number is a row of `metrics`: `(day, metric, dims, value, source)`, `day` in UTC and `dims` a JSON object with sorted keys. A new statistic is a new metric name, not a new table.

| metric | value | dims |
|---|---|---|
| `cdn.downloads` | distinct IPs that downloaded a package from download.quiet.md (a resumed or segmented download counts once) | platform, version (`latest` or `x.y.z`), channel, country |
| `cdn.download_requests` | raw GET requests for packages, for comparison | platform, version, channel, status |
| `daily.downloads` | distinct IPs per package path that got a 200/206, summed per platform family | platform (`Mac`, `Windows`, `Linux`, `Other`), channel |
| `daily.coverage` | 1: marks a day that has the `daily.*` metrics | none |
| `github.downloads_total` | GitHub's download counter when collected | platform, version, asset |
| `github.downloads` | the counter's increase since the previous day's snapshot | platform, version |
| `github.stars`, `github.forks`, `github.watchers`, `github.open_issues` | the repository's counts when collected (open issues include PRs) | none |
| `site.visitors` | distinct IPs that loaded quiet.md's home page, crawlers left out | country |
| `site.pageviews` | home page loads, crawlers left out | none |

If a same-name GitHub asset was created after the previous snapshot, its entire counter counts toward the new day. If a counter drops without evidence of a new upload, that asset contributes zero for the day and the lower count becomes the next baseline.

`channel` is `cdn` for download.quiet.md links from the site, README and release notes opened in a browser. The free plan's analytics have no query string or referer, so those links are not told apart.

`downloads_daily` sums `cdn.downloads` and `github.downloads` per day, platform and channel (`cdn`, `github`). `runs` logs every collection with its row count or error.

```sh
npx wrangler@4 d1 execute otter-stats --remote --command "SELECT * FROM downloads_daily ORDER BY day DESC LIMIT 20"
npx wrangler@4 d1 execute otter-stats --remote --command "SELECT * FROM runs ORDER BY id DESC LIMIT 10"
```

## Setup

From this directory:

```sh
npx wrangler@4 d1 migrations apply otter-stats --remote   # schema changes: add a file to migrations/
npx wrangler@4 secret put CF_API_TOKEN                       # API token: Zone › Analytics › Read on quiet.md
npx wrangler@4 secret put GITHUB_TOKEN                       # optional: any token, for GitHub's higher rate limit
npx wrangler@4 deploy
```

Each run makes up to `MAX_DAYS` (3) Cloudflare attempts per source. Days with fewer attempts get priority, with older days first when attempts tie. Failed days stay eligible after later days succeed. After a longer gap, or for the first fill, run the same collector from a machine:

```sh
CF_API_TOKEN=<token with Analytics Read and D1 Edit> node backfill.mjs [days]
```

Cloudflare only answers for the last 30 days; anything older that was missed is gone.

Run the collector regression test without network access or credentials: `node --test src/index.test.mjs`.
