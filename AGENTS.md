# Working on Artflow

## UI & Visual Testing

- Run `npm --prefix web test` for fast unit checks (`< 1s`), `npm --prefix web run test:components` for isolated Lit component + layout invariant checks, and `npm --prefix web run test:e2e` for full-stack browser tests against the real Rust server and `wiremock` provider mocks.
- Both Playwright suites write labelled visual review sheets to `web/test-results/sheets/*.png` (`cards-*.png`, `widgets-*.png`, `e2e-*.png`). After changing UI layout, styles, or node renderers, open the relevant sheets with your image reader to catch visual issues that DOM assertions cannot see.
- To browse isolated component fixtures interactively in a browser, run `npm --prefix web run harness`.
