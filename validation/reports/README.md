# Generated reports

Reports are written outside the repository by default (`--out` or a new
`/tmp/loom-validation-report-*`). This directory is only a place to copy a
reviewed report; generated artifacts are not committed automatically.

Each report contains:

- `results/<CASE-ID>.json` — one schema-validated result per case.
- `results.json` — aggregate.
- `junit.xml` — same results for CI.
- `summary.txt` — human summary.
- `artifacts/<CASE-ID>/` — stdout/stderr and declared artifacts.
