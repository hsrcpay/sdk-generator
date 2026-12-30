# Changelog

## [0.3.0](https://github.com/hsrcpay/sdk-generator/compare/v0.2.1...v0.3.0) (2026-12-30)


### Features

* carry the idempotency key on timeout and connection errors ([#11](https://github.com/hsrcpay/sdk-generator/issues/11)) ([bf4abce](https://github.com/hsrcpay/sdk-generator/commit/bf4abce964b0eb93a247227e63f5b46e985c4015))
* keep retrying a busy idempotency key and report unknown outcomes ([#11](https://github.com/hsrcpay/sdk-generator/issues/11)) ([7a33d6d](https://github.com/hsrcpay/sdk-generator/commit/7a33d6d6d6a08c2a12016ae52e95f891bf798d5b))


### Bug Fixes

* **java:** apply the timeout to the response body, not only the headers ([#13](https://github.com/hsrcpay/sdk-generator/issues/13)) ([3b878f3](https://github.com/hsrcpay/sdk-generator/commit/3b878f313dd6b760daa05c1111ecc137652f29b5))
* **typescript:** retry and wrap failures while the response body is read ([#12](https://github.com/hsrcpay/sdk-generator/issues/12)) ([f9bd323](https://github.com/hsrcpay/sdk-generator/commit/f9bd323ed01da42d700c8faf8e51447c6c8a6c71))

## [0.2.1](https://github.com/hsrcpay/sdk-generator/compare/v0.2.0...v0.2.1) (2026-12-26)


### Bug Fixes

* send false query flags and check text patterns before sending ([66f9fb7](https://github.com/hsrcpay/sdk-generator/commit/66f9fb7a16bd25a26b9f9d421f39c3f201327652))

## [0.2.0](https://github.com/hsrcpay/sdk-generator/compare/v0.1.1...v0.2.0) (2026-12-22)


### Features

* access tokens and extra templates for PHP and Java, keep released versions ([#9](https://github.com/hsrcpay/sdk-generator/issues/9)) ([5734d3c](https://github.com/hsrcpay/sdk-generator/commit/5734d3c40168df3c2d8ef8bc7bba7c0bdd90b696))
* add Python, Go, PHP and Java emitters with e2e tests ([c79af0d](https://github.com/hsrcpay/sdk-generator/commit/c79af0d5b7ed97e1cef418e2d272bb9935170024))
* add Python, Go, PHP and Java emitters with e2e tests ([db6e7fc](https://github.com/hsrcpay/sdk-generator/commit/db6e7fc004888b488029dd8d17ef3cd66710f1f0))

## [0.1.1](https://github.com/hsrcpay/sdk-generator/compare/v0.1.0...v0.1.1) (2026-12-19)


### Bug Fixes

* emitter correctness for the HSRCPay SDKs ([#6](https://github.com/hsrcpay/sdk-generator/issues/6)) ([2593e25](https://github.com/hsrcpay/sdk-generator/commit/2593e25e7b351f17bd70f21e07b5df503bbb1e31))
* read untyped query parameters as strings and skip the API version header param ([#4](https://github.com/hsrcpay/sdk-generator/issues/4)) ([77fb207](https://github.com/hsrcpay/sdk-generator/commit/77fb20782a208f532eb329e8d932d62d858b8b33))

## 0.1.0 (2026-12-19)


### Features

* GitHub Action to install and run sdkgen ([3241430](https://github.com/hsrcpay/sdk-generator/commit/32414307298d9faf0345a76f054c636ee35cda1f))
* release automation, docs and API key from environment ([4be1255](https://github.com/hsrcpay/sdk-generator/commit/4be1255df910c3ed80f7c17c17afa6ac95b0b954))
* Rust emitter with end-to-end tests ([c95a549](https://github.com/hsrcpay/sdk-generator/commit/c95a549fdf40423842debcffae6ef56ea45aea07))
* sdkgen core, CLI and TypeScript emitter ([6fb3ac8](https://github.com/hsrcpay/sdk-generator/commit/6fb3ac8102fb07e3b0ec3723dd8bb57e04d46dde))


### Bug Fixes

* keep Cargo.lock in step with release versions ([bc2e0aa](https://github.com/hsrcpay/sdk-generator/commit/bc2e0aaa8ecf1fa1551f796407626e3ab665709a))
* keep Cargo.lock in step with release versions ([a4ad570](https://github.com/hsrcpay/sdk-generator/commit/a4ad5705ff648d08472574e9ed254f497047b772))
