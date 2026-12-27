# otter-stats

A Cloudflare Worker records GitHub repository counts and release downloads in the D1 database `otter-stats`. It runs daily at 00:30 UTC and labels each snapshot with the previous UTC date.

| metric | value | dims |
|---|---|---|
| `github.downloads_total` | GitHub's download counter when collected | platform, version, asset |
| `github.downloads` | the counter's increase since the previous day's snapshot | platform, version |
| `github.stars`, `github.forks`, `github.watchers`, `github.open_issues` | the repository's counts when collected (open issues include PRs) | none |

Daily downloads are calculated only for consecutive snapshots. A missing day cannot be reconstructed from GitHub's cumulative counters.
On macOS the daily total combines DMG installers and ZIP updates for each architecture. The individual asset counters keep their full file names. Existing DMGs first establish a baseline so that older downloads are not assigned to the first collection day.
If a same-name GitHub asset was created after the previous snapshot, its entire counter counts toward the new day. If a counter drops without evidence of a new upload, that asset contributes zero for the day and the lower count becomes the next baseline.

The `downloads_daily` view groups downloads by day, platform and channel. Existing historical data is preserved. The `runs` table records each snapshot's row count or error.

## Setup

Run these commands from this directory.

```sh
npx wrangler@4 d1 migrations apply otter-stats --remote
npx wrangler@4 secret put GITHUB_TOKEN  # optional, for a higher API rate limit
npx wrangler@4 deploy
```

Run the collector tests offline with `node --test src/index.test.mjs`.
