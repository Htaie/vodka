# Recovering incomplete streamed 2D textures

The first publication starts at mip 2 but lacks data. The next change asks for mip 1 and receives a full, unshifted buffer. The original implementation selects only mip 1 and copies the missing data from the earlier texture. The fix selects mips 1 through 6 from that same buffer.

## Measured results

The same regression test fails on `6a4f304` with `(1, 2)` instead of `(1, 7)` and passes on `d6b787b`. Both values are half-open ranges.

| Input and revision | Correct pieces | Verified RGBA bytes | Retained copy pairs | Complete and cached |
|---|---:|---:|---:|---|
| 2D · 6a4f304 | 5 / 6 | 5,444 / 5,460 | 5 | No |
| 2D · d6b787b | 6 / 6 | 5,460 / 5,460 | 0 | Yes |
| Array · 6a4f304 | 7 / 12 | 9,556 / 10,920 | 10 | No |
| Array · d6b787b | 12 / 12 | 10,920 / 10,920 | 0 | Yes |

| Source of verified pixels | Mip 1 | Mip 2 | Mip 3 | Mip 4 | Mip 5 | Mip 6 |
|---|---|---|---|---|---|---|
| 2D before | New | Kept | Kept | Kept | **Missing** | Kept |
| Array before · slice 0 | New | Kept | Kept | Kept | Kept | Kept |
| Array before · slice 1 | New | **Missing** | **Missing** | **Missing** | **Missing** | **Missing** |
| 2D after | New | New | New | New | New | New |
| Array after · both slices | New | New | New | New | New | New |

Both revisions select only mip 1 for the three controls on each texture type. These use a buffer one byte short, a nonzero offset, and a shifted layout.

## Reproduce

Use an offline-capable Windows Rust build environment for VODKA, with PowerShell 7, Git, tar, and both revisions available locally. Keep `compare.ps1` and `probe.rs` together in a separate folder. Run from that folder.

```powershell
pwsh -NoProfile -File ./compare.ps1 -Repository C:\path\to\vodka
```

The script extracts a disposable archive under `subject`. It checks that only the implementation and test files differ, then verifies each implementation against the Git blob before compiling. It uses the regression test from the fixed revision for both builds. It adds one test-only descriptor helper to the extracted copy and appends `probe.rs` to the test module. The checkout stays untouched. The command writes `results.txt` and four local Cargo logs.

To run just the committed regression on the fixed revision, use the following command at the repository root.

```powershell
cargo test --locked --offline -p larp-gpu --lib mips::allocation_tests::full_read_repairs_an_incomplete_initial_texture_at_the_expected_base -- --exact
```

## Method and scope

The CPU probe fills a synthetic 64 × 64 RGBA8 texture with a distinct pattern for every level and slice. It uses the production tile layout and CPU detiler. The full buffers occupy 65,536 bytes for one slice and 131,072 bytes for two, including tiling overhead. The byte counts in the table cover only active RGBA texels from mip 1 through mip 6.

The probe omits mip 5 in the first single-slice upload and all of slice 1 in the first array upload. It calls `read_levels`, `record_pieces` and the production completion logic through `advance_with`. A CPU map replays the emitted `Op::Copy` subresource pairs. Every available byte is checked against the original pattern. A missing source stays unknown. The probe checks both the completeness flag and the cache entry and asserts that no D3D12 host was requested.

This experiment covers recovery when the full layout has already arrived. Gameplay can also supply only incremental data or separate reads per slice. The experiment establishes no particular rendered colour, affected game asset or frame-rate change.
