# Zcash wallet storage

The pristine source is the [zcash_client_sqlite 0.24.0 crate](https://crates.io/crates/zcash_client_sqlite/0.24.0). Its archive SHA-256 is `eb5b0d1c930b1f5ef65f6a76a479fe2645a7eaef1f22156a09a9e2976acda894`. The two license files come from the root of [the corresponding upstream commit](https://github.com/zcash/librustzcash/tree/799b3a02eff51936c81f1f67a1c9ac5934b609c0).

To refresh the source, compare the candidate release against that archive and run the wallet recovery tests against the unpatched candidate first. Extract the verified crate with the outer directory stripped into a fresh directory. Compare the source in this directory with the original archive to identify local changes. Carry forward only missing transaction behavior, retaining the upstream licenses. Keep the registry-normalized Cargo manifest so dependencies match the rest of the bridge. Check the resolved crate path and versions with `cargo metadata --locked` and `cargo tree -d` from the bridge.

Remove the Cargo patch and this directory when the released APIs pass the same tests. Update the lockfile, check the packaged library and rerun private regtest before distributing any change.
