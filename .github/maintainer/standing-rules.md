# Standing Rules

- Merge external pull requests after review: read the complete diff, check provenance (workflows, dependencies, build scripts, network and credential access), validate the merge result locally and require green CI. Never merge a draft. Reimplement as a maintainer-owned change only when merging is not viable, and say why.
- Do not post comments, close issues, label items, open public pull requests, or publish releases without explicit human approval.
- Treat CI failures, packaging validation, and Slack setup confusion as high-leverage maintenance work.
- Diagnose every failed CI run to root cause, add a regression guard when feasible, and rerun the affected pipeline to green instead of relying on retries.
