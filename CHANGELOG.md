# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.36](https://github.com/cargo-bins/reflink-copy/compare/v0.1.35...v0.1.36) - 2026-12-25

### Other

- *(deps)* bump taiki-e/install-action from 2.90.3 to 2.91.6 ([#278](https://github.com/cargo-bins/reflink-copy/pull/278))
- *(deps)* bump walkdir from 2.5.0 to 3.1.1 ([#281](https://github.com/cargo-bins/reflink-copy/pull/281))

## [0.1.35](https://github.com/cargo-bins/reflink-copy/compare/v0.1.34...v0.1.35) - 2026-12-25

### Fixed

- Make reflink_or_copy fall back on any clone error, into the same file ([#270](https://github.com/cargo-bins/reflink-copy/pull/270))
- Don't empty a file reflinked to itself ([#269](https://github.com/cargo-bins/reflink-copy/pull/269))
- Copy the integrity setting to the destination on Windows ([#275](https://github.com/cargo-bins/reflink-copy/pull/275))

### Other

- Drop rustix, support ReflinkBlockBuilder on Android ([#271](https://github.com/cargo-bins/reflink-copy/pull/271))
- Bump windows-sys from 0.61.2 to 0.101.0 ([#260](https://github.com/cargo-bins/reflink-copy/pull/260))
- Update the docs, require reflink on macOS CI, edition 2024 ([#274](https://github.com/cargo-bins/reflink-copy/pull/274))
- replace cfg-if with cfg_select!, MSRV 1.95 ([#273](https://github.com/cargo-bins/reflink-copy/pull/273))
- Check macOS and Windows on Linux runners ([#276](https://github.com/cargo-bins/reflink-copy/pull/276))

## [0.1.34](https://github.com/cargo-bins/reflink-copy/compare/v0.1.33...v0.1.34) - 2026-12-05

### Fixed

- Flush the source before cloning on Windows ([#258](https://github.com/cargo-bins/reflink-copy/pull/258))

### Other

- Bump windows-sys from 0.61.1 to 0.101.0 ([#256](https://github.com/cargo-bins/reflink-copy/pull/256))

## [0.1.33](https://github.com/cargo-bins/reflink-copy/compare/v0.1.32...v0.1.33) - 2026-11-14

### Other

- Use windows-sys instead of windows ([#245](https://github.com/cargo-bins/reflink-copy/pull/245))
- Bump taiki-e/install-action from 2.87.29 to 2.90.3 ([#243](https://github.com/cargo-bins/reflink-copy/pull/243))

## [0.1.32](https://github.com/cargo-bins/reflink-copy/compare/v0.1.31...v0.1.32) - 2026-11-02

### Other

- Show required features on docs.rs ([#236](https://github.com/cargo-bins/reflink-copy/pull/236))
- Fix out-of-order changelog ([#235](https://github.com/cargo-bins/reflink-copy/pull/235))

## [0.1.31](https://github.com/cargo-bins/reflink-copy/compare/v0.1.30...v0.1.31) - 2026-11-01

### Other

- Add `ReflinkOp` trait with `File` and `cap-std` support ([#232](https://github.com/cargo-bins/reflink-copy/pull/232))
- Fix test-windows-refs: create 2GB ReFS drives ([#233](https://github.com/cargo-bins/reflink-copy/pull/233))
- Bump taiki-e/install-action from 2.87.20 to 2.87.29 ([#225](https://github.com/cargo-bins/reflink-copy/pull/225))
- extract new job test-windows-refs ([#216](https://github.com/cargo-bins/reflink-copy/pull/216))
- Bump taiki-e/install-action from 2.85.3 to 2.87.20 ([#213](https://github.com/cargo-bins/reflink-copy/pull/213))
- Bump taiki-e/install-action from 2 to 2.85.3 ([#183](https://github.com/cargo-bins/reflink-copy/pull/183))
- Bump actions/checkout from 6 to 7 ([#177](https://github.com/cargo-bins/reflink-copy/pull/177))

## [0.1.30](https://github.com/cargo-bins/reflink-copy/compare/v0.1.29...v0.1.30) - 2026-06-18

### Other

- Fix reflink: copy over permissions ([#174](https://github.com/cargo-bins/reflink-copy/pull/174))

## [0.1.29](https://github.com/cargo-bins/reflink-copy/compare/v0.1.28...v0.1.29) - 2026-03-04

### Fixed

- exclude sparc/sparc64 from linux reflink path ([#164](https://github.com/cargo-bins/reflink-copy/pull/164))

### Other

- Bump actions/checkout from 5 to 6 ([#148](https://github.com/cargo-bins/reflink-copy/pull/148))

## [0.1.28](https://github.com/cargo-bins/reflink-copy/compare/v0.1.27...v0.1.28) - 2025-09-08

### Other

- Support windows 0.61.0 as well as 0.62.0 ([#135](https://github.com/cargo-bins/reflink-copy/pull/135))

## [0.1.27](https://github.com/cargo-bins/reflink-copy/compare/v0.1.26...v0.1.27) - 2025-09-05

### Other

- Bump windows from 0.61.0 to 0.62.0 ([#131](https://github.com/cargo-bins/reflink-copy/pull/131))
- Bump actions/checkout from 4 to 5 ([#124](https://github.com/cargo-bins/reflink-copy/pull/124))

## [0.1.26](https://github.com/cargo-bins/reflink-copy/compare/v0.1.25...v0.1.26) - 2025-03-19

### Other

- Bump windows from 0.60.0 to 0.61.0 ([#106](https://github.com/cargo-bins/reflink-copy/pull/106))

## [0.1.25](https://github.com/cargo-bins/reflink-copy/compare/v0.1.24...v0.1.25) - 2025-03-08

### Other

- Bump rustix from 0.38.34 to 1.0.1 ([#101](https://github.com/cargo-bins/reflink-copy/pull/101))

## [0.1.24](https://github.com/cargo-bins/reflink-copy/compare/v0.1.23...v0.1.24) - 2025-02-25

### Other

- Bump windows from 0.59.0 to 0.60.0 ([#98](https://github.com/cargo-bins/reflink-copy/pull/98))

## [0.1.23](https://github.com/cargo-bins/reflink-copy/compare/v0.1.22...v0.1.23) - 2025-01-18

### Other

- Implement reflink_block for lunix ([#93](https://github.com/cargo-bins/reflink-copy/pull/93))

## [0.1.22](https://github.com/cargo-bins/reflink-copy/compare/v0.1.21...v0.1.22) - 2025-01-11

### Other

- Add reflink_block function ([#85](https://github.com/cargo-bins/reflink-copy/pull/85))

## [0.1.21](https://github.com/cargo-bins/reflink-copy/compare/v0.1.20...v0.1.21) - 2025-01-08

### Other

- Bump windows from 0.58.0 to 0.59.0 ([#90](https://github.com/cargo-bins/reflink-copy/pull/90))

## [0.1.20](https://github.com/cargo-bins/reflink-copy/compare/v0.1.19...v0.1.20) - 2024-11-10

### Other

- Implement check_reflink_support for windows ([#83](https://github.com/cargo-bins/reflink-copy/pull/83))
- Fail reflink_or_copy if target file already exist ([#81](https://github.com/cargo-bins/reflink-copy/pull/81))
- Bump tempfile from 3.8.0 to 3.12.0 ([#77](https://github.com/cargo-bins/reflink-copy/pull/77))

## [0.1.19](https://github.com/cargo-bins/reflink-copy/compare/v0.1.18...v0.1.19) - 2024-07-04

### Other
- Bump windows from 0.57.0 to 0.58.0 ([#74](https://github.com/cargo-bins/reflink-copy/pull/74))
- Use release-plz in publish.yml ([#72](https://github.com/cargo-bins/reflink-copy/pull/72))
