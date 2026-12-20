# Flight bench: the edge worker

Serves the comparison page and exposes the bench's object store read-only. It
sits behind an access policy and checks the policy's token itself on every
request, so a misrouted request without a valid token gets nothing.

Every reading of a run happens here: the worker opens a run's one file,
`runs/<scenario>/<digest>/<version>/<run>/session.mcap`, through the bucket
binding by byte ranges with the MCAP indexed reader (`src/mcap/`), and answers
the page's read-only API (`../shared/api.ts`). The store's bytes are never
served as such: no route reaches an object by its key.

| Request | Answer |
|---|---|
| `GET /api/v1/scenarios` | scenario name to its digests, listed by prefix under `runs/` |
| `GET /api/v1/runs?scenario=<s>&digest=<d>` | engine version to its finished runs (manifest and summary each); an unfinished run is left out, told by two ranged reads |
| `GET /api/v1/run/<s>/<d>/<version>/<run>` | the run: manifest, summary, its timeline windows, whether it carries `/anomalies`, the flight, `/video` |
| `GET /api/v1/run/<...>/timeline/<w>` | the drawn frames of window `w` (3600 steps): frame, step, tape instant, wall instant, pace |
| `GET /api/v1/run/<...>/anomalies/<w>` | the `/anomalies` rows of window `w`, by detector, as columns |
| `GET /api/v1/run/<...>/flight` | the flight as composed, per tape frame, or `null` |
| `GET /api/v1/run/<...>/video/<n>[?after=<p>]` | the H.264 access units from the key frame at or before drawn frame `n` (or from `p + 1`), framed as `shared/api.ts` says; the codec string and whether the decoder restarts in headers |
| anything else | the page's static files (also behind the token) |
| any method but GET and HEAD | 405 |

A run's responses are cached as immutable: a finished run never changes. A
segment of a path is letters, digits, `.`, `_` and `-` and never `.` or `..`
(`src/keys.ts`), so no request reaches a tape, a corridor archive or anything
outside `runs/`. A run without the manifest is 404, a session that does not
read as the contract says is 422 with a readable message.

- No token: 401. A token that is not valid (signature, issuer, audience,
  expiry, algorithm, unknown key): 403. The worker refuses everything (500) if
  the two access variables below are not set.
- The signing keys come from `https://<team>/cdn-cgi/access/certs`, cached ten
  minutes; the token is verified with the platform's WebCrypto (RS256).
- The bucket is a binding: no access key is in the worker or its configuration.
- `workers_dev = false` and `preview_urls = false`: the worker answers on its
  custom domain only; there is no public development route.

## Tests

`npm test` (from `integrations/bench/web`) calls the worker's entry
(`handle`) in node, over a bucket in memory (`test/worker/memory-bucket.ts`),
with a stub for the page and a local signing-key fetch. They cover the token
cases, the key cache, the missing access configuration, every API route and
its refusals, read-only and HEAD; the page's own reading goes through the same
API in `test/worker/session.test.ts` and `store.test.ts`. They do not cover the
platform's own bindings and cache, nor a real deploy: `wrangler` bundles the
TypeScript entry (`src/index.ts`) at deploy time, and nothing in CI runs that
bundle.

## Deploying (done by the owner, not by this repository)

Nothing of the account, the bucket or the domain is in the repository.
`wrangler.toml` is a template; `npm run deploy` builds the page into `dist/` (`astro build`),
renders `wrangler.generated.toml` (ignored by git) from these values, and runs
`wrangler deploy` on it:

| Value | What |
|---|---|
| `BENCH_BUCKET` | name of the bucket holding the bench's store |
| `BENCH_DOMAIN` | the custom domain the page is served on |
| `ACCESS_TEAM` | the access policy's team domain, `<name>.cloudflareaccess.com` |
| `ACCESS_AUD` | the access application's audience tag |
| `CLOUDFLARE_ACCOUNT_ID` | the account that owns the domain's zone (or a logged-in `wrangler`) |

```sh
cd integrations/bench/web
npm ci
BENCH_BUCKET=... BENCH_DOMAIN=... ACCESS_TEAM=... ACCESS_AUD=... npm run deploy
```

The access application must cover `BENCH_DOMAIN`; docs/23-flight-bench.md
section 8 lists what only the owner can do (the account login, the bucket, the
policy). The deploy script checks the shape of each value and refuses to run
with one missing.
