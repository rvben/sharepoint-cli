# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/).

## [0.1.10](https://github.com/rvben/sharepoint-cli/compare/v0.1.9...v0.1.10) - 2026-12-07

### Added

- **files**: download Teams transcripts as JSON with speaker names ([2f1e5e8](https://github.com/rvben/sharepoint-cli/commit/2f1e5e8ef3d52a5f9ab4ebbac97cf86fb35c673c))

### Fixed

- **deps**: update serde_json to 1.0.157 ([8a9ebe0](https://github.com/rvben/sharepoint-cli/commit/8a9ebe02ccab503469dde9b4e88a1aae704c20f2))

## [0.1.9](https://github.com/rvben/sharepoint-cli/compare/v0.1.8...v0.1.9) - 2026-12-07

### Fixed

- **rest**: retry sharing-link and transcript requests with an app token ([00a1ed2](https://github.com/rvben/sharepoint-cli/commit/00a1ed2abecbe263f1f8f7fe21a46c2471e80ed1))
- **rest**: report redacted link access diagnostics ([7213b54](https://github.com/rvben/sharepoint-cli/commit/7213b54ae4aadbe3e4d1bc18159cce9c51185f2b))
- **auth**: distinguish permission denials from expired sessions ([cccb5cb](https://github.com/rvben/sharepoint-cli/commit/cccb5cbcc92641d3de7600f77a3e41baae9b6739))

## [0.1.8](https://github.com/rvben/sharepoint-cli/compare/v0.1.7...v0.1.8) - 2026-12-03

### Added

- **files**: support SharePoint sharing links and Teams transcripts ([8b5492e](https://github.com/rvben/sharepoint-cli/commit/8b5492e3ef57babf3a548ed667d2620c0a525178))

## [0.1.7](https://github.com/rvben/sharepoint-cli/compare/v0.1.6...v0.1.7) - 2026-12-03

### Fixed

- **files**: tell a replaced directory from a download's own on Windows ([c8c74d8](https://github.com/rvben/sharepoint-cli/commit/c8c74d8a5a3d3dfdeff73434433a0251ee0914b5))
- **nix**: build the macOS package without ps in its check phase ([da9638f](https://github.com/rvben/sharepoint-cli/commit/da9638f1614bd8e1f00da2f2b424fc498f1100a5))
- **reference**: reach libraries on subsites and the tenant root site by URL ([40dbe22](https://github.com/rvben/sharepoint-cli/commit/40dbe22ed9a430faa4c1fe3d2fce5d67b9e95d4c))

## [0.1.6](https://github.com/rvben/sharepoint-cli/compare/v0.1.5...v0.1.6) - 2026-12-02

### Added

- add an interactive browser (sharepoint tui) ([6e50547](https://github.com/rvben/sharepoint-cli/commit/6e50547b8dea9fb2d42ca4101609b39359752014))

### Fixed

- **pagination**: resume a page token only for the listing that issued it ([23b0c5f](https://github.com/rvben/sharepoint-cli/commit/23b0c5fd0f0338220acf086abdaa892d455997a6))
- **files**: accept the tenant's root site URL as a site reference ([5f2aa65](https://github.com/rvben/sharepoint-cli/commit/5f2aa65f2a1cc1ae3c29b695e713faf35647a40c))
- **files**: remove the directories a failed download created ([641c2ea](https://github.com/rvben/sharepoint-cli/commit/641c2ea5b8e042397baea4d3a675765e9f7fb3b4))
- **files**: open a library view URL at the folder it names ([724cc20](https://github.com/rvben/sharepoint-cli/commit/724cc2092d003d1da76a49e79da60c5c2a5fd7ea))
- **files**: find a library by the name in its URL as well as its title ([cfc0e7f](https://github.com/rvben/sharepoint-cli/commit/cfc0e7f51b74e3cc3c0eef1d3e05c1044272059a))
- **rest**: percent-encode the path in item web URLs ([246b951](https://github.com/rvben/sharepoint-cli/commit/246b951978e32fe8f2195179750348bee3dd39b9))
- **files**: report an unknown size as null, not 0 ([e6f7d5b](https://github.com/rvben/sharepoint-cli/commit/e6f7d5b95b0124602dd5d12a09c017a69f35de2f))
- **auth**: reject a token lifetime no timestamp can hold ([7c27457](https://github.com/rvben/sharepoint-cli/commit/7c274570c12c3265a6d347002b0b12188204de54))
- **output**: keep the exit code when an error cannot be written ([00b0c12](https://github.com/rvben/sharepoint-cli/commit/00b0c124bd460774c7d4224c112ba51404e5cb66))
- keep pre-authenticated download URLs out of error messages ([7962a55](https://github.com/rvben/sharepoint-cli/commit/7962a55119a304d2235e27f757a0be865c6a8019))
- **files**: report decoded item paths, and no path when it is unknown ([4bf85d3](https://github.com/rvben/sharepoint-cli/commit/4bf85d3fae37fbcc24281baef4ea43e575e38f65))
- **auth**: keep token refresh going when the caller that started it is cancelled ([60a5386](https://github.com/rvben/sharepoint-cli/commit/60a5386ac9ec1e5e0c97472cf3a53b12609c0d95))

## [0.1.5](https://github.com/rvben/sharepoint-cli/compare/v0.1.4...v0.1.5) - 2026-12-02

### Added

- **auth**: sign in over a private DevTools pipe on Linux and macOS ([7c8b9b4](https://github.com/rvben/sharepoint-cli/commit/7c8b9b43823b73e2f54e62b120e3ac5cf2452520))

## [0.1.4](https://github.com/rvben/sharepoint-cli/compare/v0.1.3...v0.1.4) - 2026-12-02

### Fixed

- **auth**: stop refusing a browser profile after a browser crash ([57580c8](https://github.com/rvben/sharepoint-cli/commit/57580c8513975edf761ea35ffe94c76da3bda167))

## [0.1.3](https://github.com/rvben/sharepoint-cli/compare/v0.1.2...v0.1.3) - 2026-12-01

### Added

- **schema**: list environment variables in schema and auth login help ([bb697fa](https://github.com/rvben/sharepoint-cli/commit/bb697fae630e7c469097531ee45f120f3463a105))

### Fixed

- **auth**: refuse a browser profile held by a running browser before launching ([2a83838](https://github.com/rvben/sharepoint-cli/commit/2a838385ceba3462f240437539a94fcd8261c867))

## [0.1.2](https://github.com/rvben/sharepoint-cli/compare/v0.1.1...v0.1.2) - 2026-12-01

### Added

- **auth**: reuse a browser profile between rest sign-ins ([154861e](https://github.com/rvben/sharepoint-cli/commit/154861ea4d51a487104b975f82257368b964b035))

## [0.1.1](https://github.com/rvben/sharepoint-cli/compare/v0.1.0...v0.1.1) - 2026-11-06

### Fixed

- report total as the collection size or null, never the page size ([87c07d6](https://github.com/rvben/sharepoint-cli/commit/87c07d6ae260b0b3f292556f14aaa59368a1d7fe))
- keep reading search pages until files find reaches --limit ([0353186](https://github.com/rvben/sharepoint-cli/commit/035318691463a3c137c7afd47300a69c27926850))
- search only the referenced folder in files find ([2d50eb4](https://github.com/rvben/sharepoint-cli/commit/2d50eb45d71f84d8eb6a8d4f8c346ff46a8172e0))
- name the missing argument in command-line errors ([0ddf284](https://github.com/rvben/sharepoint-cli/commit/0ddf28476b8e1a9e43d510fd383868352025f641))

## [0.1.0](https://github.com/rvben/sharepoint-cli/compare/v0.0.14...v0.1.0) - 2026-11-03

### Added

- harden downloads and automation across platforms ([f89f433](https://github.com/rvben/sharepoint-cli/commit/f89f433e24a6bcc388d8fd89f0929244a178f430))

## [0.0.14](https://github.com/rvben/sharepoint-cli/compare/v0.0.13...v0.0.14) - 2026-11-03

### Added

- **testing**: add reusable SharePoint REST simulator ([3962a14](https://github.com/rvben/sharepoint-cli/commit/3962a142fd9fcd57cf8445b2c980754c21e6e18a))

### Fixed

- **config**: honor XDG paths across platforms ([45c0804](https://github.com/rvben/sharepoint-cli/commit/45c08049b82b2f7f5c2c09030d9e78a47d45573d))

## [0.0.13](https://github.com/rvben/sharepoint-cli/compare/v0.0.12...v0.0.13) - 2026-11-03

### Added

- **rest**: list OneDrive document libraries as business drives ([d542480](https://github.com/rvben/sharepoint-cli/commit/d542480df20ed8ec8f5860b42a9f0724668df0cc))
- add SharePoint REST backend with browser-session login ([ae7759b](https://github.com/rvben/sharepoint-cli/commit/ae7759b211120a505907f144ebafaf78be416376))
- **nix**: add reproducible packages and native CI checks ([ea64c30](https://github.com/rvben/sharepoint-cli/commit/ea64c303ad31a41d7f7342640fb85b55d10cc8c8))

## [0.0.12](https://github.com/rvben/sharepoint-cli/compare/v0.0.11...v0.0.12) - 2026-09-27

### Fixed

- **deps**: update rustls to 0.23.45 for RUSTSEC-2026-0285 ([4ab30be](https://github.com/rvben/sharepoint-cli/commit/4ab30be8bde54549d7b2a9386af8f8c93ac9bfa1))

## [0.0.11](https://github.com/rvben/sharepoint-cli/compare/v0.0.10...v0.0.11) - 2026-09-03

### Added

- **auth**: standardize authentication workflow ([f5089b7](https://github.com/rvben/sharepoint-cli/commit/f5089b7c0cfeab9837a1b539c88d07327bd4cf9e))

## [0.0.10](https://github.com/rvben/sharepoint-cli/compare/v0.0.9...v0.0.10) - 2026-08-26

### Added

- **onboarding**: support headless setup ([73ce208](https://github.com/rvben/sharepoint-cli/commit/73ce2082ba369d56725652da87ba85b52bd72f3b))
- **cli**: add diagnostics and suite conventions ([405fa72](https://github.com/rvben/sharepoint-cli/commit/405fa72ad7b6bbfa5d30b8fce3fc857b2020e338))

### Fixed

- **ci**: install pinned Rust components ([fb46fe3](https://github.com/rvben/sharepoint-cli/commit/fb46fe34e320c392f0a2b6ad87b723d9f230ff68))
- **release**: make crates publish idempotent ([fe4459c](https://github.com/rvben/sharepoint-cli/commit/fe4459cec3e309d93b6873a57dac3329a4809d71))

## [0.0.8](https://github.com/rvben/sharepoint-cli/compare/v0.0.7...v0.0.8) - 2026-06-20

### Added

- **schema**: fill missing output_fields for config show and init ([5738d13](https://github.com/rvben/sharepoint-cli/commit/5738d13afc11a32e62432800cc526a34fab4b4dc))

## [0.0.7](https://github.com/rvben/sharepoint-cli/compare/v0.0.6...v0.0.7) - 2026-06-11

### Added

- make sharepoint CLI fully compliant with clispec v0.2 (24/24) ([8cfc497](https://github.com/rvben/sharepoint-cli/commit/8cfc497b893abea59eb5d029ba7ac2655d966292))

### Fixed

- remove no-op --yes from init; expose sites use --yes to schema bypass check ([0a2ea3e](https://github.com/rvben/sharepoint-cli/commit/0a2ea3e2b0a64d387d27472f42c134cf81c3699f))

## [0.0.6](https://github.com/rvben/sharepoint-cli/compare/v0.0.5...v0.0.6) - 2026-05-06

## [0.0.5](https://github.com/rvben/sharepoint-cli/compare/v0.0.4...v0.0.5) - 2026-05-06

### Added

- **graph**: accept HTTP-date in Retry-After header ([d0083da](https://github.com/rvben/sharepoint-cli/commit/d0083da415e8c9d9e38e8e0de5851f8719615ee7))
- **auth**: require client_id and surface a friendly error when missing ([268085f](https://github.com/rvben/sharepoint-cli/commit/268085f2c9af7ed0e9470a3b8928d2d047582975))

### Fixed

- **files**: use Option<usize> for --limit to detect explicit value ([ce4c14e](https://github.com/rvben/sharepoint-cli/commit/ce4c14e1b3cb2f24cf119d5d8f55382a99d577b9))
- **auth**: use SHAREPOINT_REFRESH_TOKEN to bootstrap auth ([a41e178](https://github.com/rvben/sharepoint-cli/commit/a41e178952a6e4ad94bd61c21f97ca354622060a))
- **auth**: apply redactor to OAuth2Error.error_description ([1230534](https://github.com/rvben/sharepoint-cli/commit/1230534cf6048f72955cf113089525804184ff0b))
- **auth**: release mutex across file I/O and network in access_token ([3f00c7a](https://github.com/rvben/sharepoint-cli/commit/3f00c7ab15a87ec2299a53a9e584620d8276eafd))
- **auth**: always emit device-code prompt under --quiet ([ad3ec75](https://github.com/rvben/sharepoint-cli/commit/ad3ec75a49a815b39e73cab80e1ff40dcd58407e))
- **auth**: retry transient errors on token endpoint ([1e9c5f5](https://github.com/rvben/sharepoint-cli/commit/1e9c5f58a847b347fe13d680289f0fcbb09b648a))
- **auth**: redact token-endpoint error bodies ([be11124](https://github.com/rvben/sharepoint-cli/commit/be11124c0d1bf9e039bf6b03145a26bf32c38a2e))
- **pagination**: cursor preserves mid-page progress ([88b9dab](https://github.com/rvben/sharepoint-cli/commit/88b9dabab8478bf2e3238c0afbb34999267565e0))
- **drives**: paginate drives list to fetch all pages ([7fd8a53](https://github.com/rvben/sharepoint-cli/commit/7fd8a53ec3816bdb22acc834eebc0a8e60866203))
- **files**: reject pagination flags when --recursive is set ([d6e7c2f](https://github.com/rvben/sharepoint-cli/commit/d6e7c2f3152e7f65cde51494e4e1f56496debd3e))
- **graph**: validate page-token host before attaching bearer ([ba954a6](https://github.com/rvben/sharepoint-cli/commit/ba954a6e78939bd47e1f3d8798e9fb501073db10))
- **graph**: percent-encode user query in search URL ([74b8b57](https://github.com/rvben/sharepoint-cli/commit/74b8b57829f9d3eacd8130f1b3a44e243528fc0b))
- **reference**: decode percent-escapes in colon-separated forms ([744736f](https://github.com/rvben/sharepoint-cli/commit/744736f0691e889dbbd4ce9cfc1529dc6478fd48))
- **reference**: stop double-decoding id= query values ([d2eb4e2](https://github.com/rvben/sharepoint-cli/commit/d2eb4e29730954ad7b31f5e7aca5fe62eb0da41c))
- **cli**: route clap parse errors through JSON-error-on-stdout contract ([a9e806e](https://github.com/rvben/sharepoint-cli/commit/a9e806e4bf4547e3852bddd49f786f3524e08d95))
- **auth**: canonicalize tenant to GUID after login ([20dae78](https://github.com/rvben/sharepoint-cli/commit/20dae7865c41d3e18a3f5b03253895aca9b78452))

## [0.0.4](https://github.com/rvben/sharepoint-cli/compare/v0.0.3...v0.0.4) - 2026-05-04

### Fixed

- **release**: rename PyPI distribution to sharepoint-cli-rs ([f51cd42](https://github.com/rvben/sharepoint-cli/commit/f51cd42520eea7f31e4dd1625b920fb828ba0e96))

## [0.0.3](https://github.com/rvben/sharepoint-cli/compare/v0.0.2...v0.0.3) - 2026-05-04

### Fixed

- **release**: use uv publish instead of twine for PyPI ([b262ca2](https://github.com/rvben/sharepoint-cli/commit/b262ca20f3effa0dba376d41d39ac73814e8d2b5))

## [0.0.2](https://github.com/rvben/sharepoint-cli/compare/v0.0.1...v0.0.2) - 2026-05-04

### Added

- **release**: add maturin/PyPI scaffolding and release workflow ([bae8c15](https://github.com/rvben/sharepoint-cli/commit/bae8c157df17866d2e222a325f8708d366ee809b))

## [0.0.1] - 2026-05-04

### Added

- **drives**: accept spo:// URI form in drives list site argument ([e94947d](https://github.com/rvben/sharepoint-cli/commit/e94947dde7d283ad21419a49ff99c4bb109b5289))
- implement config show/path with masked secrets ([c9ca3a7](https://github.com/rvben/sharepoint-cli/commit/c9ca3a70bf1a02723d6fdee1908da68d03272337))
- implement init with interactive setup and device-code login ([0776d2f](https://github.com/rvben/sharepoint-cli/commit/0776d2f413038ba68cead1db45ba54082623c166))
- **files**: implement ls/stat/download/find ([cae16c6](https://github.com/rvben/sharepoint-cli/commit/cae16c6ae67877b8530b613294db3585b173d498))
- **drives**: list libraries on a site ([d8254f7](https://github.com/rvben/sharepoint-cli/commit/d8254f74a4be0cdd3d9480b694f53b1299408693))
- **sites**: reject sites use in read-only mode ([eaddbab](https://github.com/rvben/sharepoint-cli/commit/eaddbabf9363285607b1ed940f5a335ea953e810))
- **sites**: implement list (followed/search) and use ([c2706e5](https://github.com/rvben/sharepoint-cli/commit/c2706e53cbe8504727ab278f2da798ba07ba6844))
- **auth**: implement login, logout, status commands ([8a4cdb1](https://github.com/rvben/sharepoint-cli/commit/8a4cdb19ced6e9c8f143798ef7e55b60365b6e4e))
- **cli**: add scaffold with clap derive subcommands and dispatcher ([9b9ac45](https://github.com/rvben/sharepoint-cli/commit/9b9ac45169f0b579fb887f38fbfc42dd8d5649c1))
- **graph**: add drive-scoped search with shell-glob matcher ([3966aa7](https://github.com/rvben/sharepoint-cli/commit/3966aa7e356fb804160c59617c46ee076e2bf7d9))
- **graph**: add streaming download ([873fc7a](https://github.com/rvben/sharepoint-cli/commit/873fc7a19100da101920bc3d6b46dce1e985f239))
- **graph**: add drive lookup, item listing, and canonical-shape mapper ([20eae65](https://github.com/rvben/sharepoint-cli/commit/20eae6512d4c17205dc330e705aa2a9bf2a632b1))
- **graph**: add site discovery with alias map and pagination ([b12b24c](https://github.com/rvben/sharepoint-cli/commit/b12b24c954af9afe27bfbba6cb4a21dace47182f))
- **graph**: add GraphClient with retry/backoff and paging ([3d7f22f](https://github.com/rvben/sharepoint-cli/commit/3d7f22f06a9933ceaf5afa13df1b2ebfa40f6707))
- **auth**: add AuthContext with auto-refresh and 60s margin ([1c8a536](https://github.com/rvben/sharepoint-cli/commit/1c8a536ef3500ecdf5ecdc12b2b19947993e07b4))
- **auth**: add device-code flow with polling state machine ([eb4ec4b](https://github.com/rvben/sharepoint-cli/commit/eb4ec4be0f253bdf3edc025c09530bf8e00f76c3))
- add token cache with atomic 0600 writes ([924ad00](https://github.com/rvben/sharepoint-cli/commit/924ad009ef0930327451327c59aefa12cf934c0d))
- add reference parser supporting all 5 input forms ([29f6452](https://github.com/rvben/sharepoint-cli/commit/29f64520c72c3f161e9590ff0193c2f209ba0d15))
- add config module with profiles, env overrides, and resolution order ([3965f93](https://github.com/rvben/sharepoint-cli/commit/3965f9337a98a6bc0a9cb51bf8ecf7a7f0e28cc6))
- add OutputConfig with JSON-error-on-stdout contract ([5c68729](https://github.com/rvben/sharepoint-cli/commit/5c687290bec2e33acda5c54f9be3407d73f47e0a))
- add CliError with structured exit codes ([39d719e](https://github.com/rvben/sharepoint-cli/commit/39d719ee8a6ebfde083622e257c113cc62877ffe))

### Fixed

- **files**: paginate find to match plan spec ([6c591fa](https://github.com/rvben/sharepoint-cli/commit/6c591fa9ed226e079c98860655c7e069ea7b1806))
- **files**: align ls/download/find with plan spec ([c8661a7](https://github.com/rvben/sharepoint-cli/commit/c8661a769aed14501dcb7c12f1c2179ab768bed6))
- **tests**: write auth-status fixture cache to binary's actual path ([501c45b](https://github.com/rvben/sharepoint-cli/commit/501c45b095e4db71006a8255c02f1ccf1723f196))
- **graph**: percent-encode drive paths and drop unwrap in canonical mapper ([f91f4df](https://github.com/rvben/sharepoint-cli/commit/f91f4df5680071ad1db5c592d0229b114778af69))
- **graph**: derive list source from decoded page token path ([d70527a](https://github.com/rvben/sharepoint-cli/commit/d70527a006b070a41f3fe999a9c43bc4fde477fb))
- **graph**: cap Retry-After at 60s and drop dead pow guard ([66d7c9c](https://github.com/rvben/sharepoint-cli/commit/66d7c9c2a353847eeec52e1da364356b70aeac65))
- **auth**: make refresh_token and Account.name Option<String> ([d30e5f7](https://github.com/rvben/sharepoint-cli/commit/d30e5f7d32e6b0496794176bdfc8ba5ad88fd1d5))
