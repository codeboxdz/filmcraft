# fixtures

These files are a byte-exact copy of `~/workspace/warnwatch/fixtures/` (real trimmed data from the Stranger Things S01E01 EN/FR cuts), made with `cp -r` on 2026-11-27 (decision D6 and D12 in `docs/decisions.md`).

Source: Warnwatch commit `a116379d2b901e638181d8f91395c7068651a7a7`.

| File | sha256 |
|------|--------|
| `en-events.json` | `135258d1b5925d9d39fa1546f2f25d57b3d1d39b55cc3a3c9629787fe5dd24c6` |
| `en-hits.json` | `c800647913babbd43553c733cd738a3094e990480cb9625f6ac97afe61099303` |
| `fr-events.json` | `2a642b64c146de73e3755c5f3bb8963e805dc70369d7a54f233f85378cc2095c` |
| `fr-hits.json` | `ce234397e0cc82f221239a40e1c7ee35329d24323b45e2aaf03d6c5bb9bfc20f` |
| `peaks-100-160.json` | `4c02e8188d6b2aa8aaf7559553af4a26012796b58535fa606146ae4b4a58a4a9` |
| `stranger-s01e01/hits-slice.json` | `717154f82b24404deaface2ebb62dfade49102a3bba872fc1d19a5b5f3169706` |
| `stranger-s01e01-en/hits-slice.json` | `9488cea600991bd74af67990a2bb0b85946ba48e7955dfd08a777ecf3a3f3945` |

Do not edit these files; if Warnwatch's fixtures change, re-copy them and update this table.

The six files under `review-fr-s01e04/` are not part of the Warnwatch fixture copy. Provenance:

| File | sha256 |
|------|--------|
| `review-fr-s01e04/review/annotations.json` | `f106fd459ee747f3a937374ec4459a3b77ceabfea7f446f453f5fb7b9285a12d` |
| `review-fr-s01e04/review/edits.json` | `2db44e328f82bfe3a1c1fcf1dbfdb2e8fec592ee67da8cf2865bbcd2adfa9ba0` |
| `review-fr-s01e04/review/history/edit-ops-202630703.jsonl` | `e74656a851dacb5a90aba3fa6ec77ddaa3993c94fde73c254099cf38d208afa5` |
| `review-fr-s01e04/review/history/ops-20261126.jsonl` | `1056e702c99738c3934639216816debc381c785fdef240de2a5f6a63d955ff5b` |
| `review-fr-s01e04/review/history/snap-2026-11-26.json` | `03a4acb55ef88c9e069f22c451a2e30f9a93d709ae37e09d898d6c3c46732abb` |
| `review-fr-s01e04/review/preview/shots.json` | `336c97d2f97bf8d2431f5a46a15238d15fc66e9702354e8253fbc5fb28ec51ac` |

- `review/annotations.json`: byte-identical copy of the real S01E04 cut's `review/annotations.json`, taken with the WC2 scratch-cut setup (the exact copy command was not recorded); re-verified against the cut by sha256, read-only.
- `review/edits.json`: byte-identical copy of the real cut's `review/edits.json`, taken at the same WC2 scratch-cut setup; re-verified against the cut by sha256.
- `review/history/edit-ops-202630703.jsonl`: byte-identical copy of the real cut's `review/history/edit-ops-202630703.jsonl`, taken at the same WC2 scratch-cut setup; re-verified by sha256.
- `review/history/ops-20261126.jsonl`: byte-identical copy of the real cut's `review/history/ops-20261126.jsonl`, taken at the same WC2 scratch-cut setup; re-verified by sha256.
- `review/history/snap-2026-11-26.json`: byte-identical copy of the real cut's `review/history/snap-2026-11-26.json`, taken at the same WC2 scratch-cut setup; re-verified by sha256.
- `review/preview/shots.json`: real 416-start shot scan generated in WC12 (Item C) from the scratch proxy copy and copied to fixtures for the headless snap test; no proxy video was copied.
