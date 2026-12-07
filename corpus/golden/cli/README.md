<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# CLI vectors as one table

`vectors.json` is the 80 argument vectors of the four `CLI-01-vectors-*.md` files, built by the vector runner:
`python3 -I scripts/cli/vectors.py build --out corpus/golden/cli/vectors.json` (format `version` 1; fields `id`, `source`,
`command`, `argv`, `family`, `route`, `reason`). The validation of the same run passes: `ok: 80 vectors from 4 files`, and the
counts stated in each file agree with the rows.

Routes: `handled` 15, `parse-ok` 14, `fallback` 51. No vector was run against an `sme` binary (none exists); the routes are the
expected ones under E-06 and E-03.
