# Baselines

Approved baseline: [`A/ad753b8908f613c2ee6e6194f47a09fb8c8fd0d0/`](A/ad753b8908f613c2ee6e6194f47a09fb8c8fd0d0/)
(2026-11-27, 64/64 checks; see its `README.md`).

Baseline rules:

- One directory per commit: `baselines/<machine>/<full-or-short-commit>/`.
- Store `results.json`, `junit.xml`, `environment.json` and the binary/config
  hashes. Do not store full temp trees.
- A baseline is tied to a machine fingerprint and binary SHA-256.
- Review before replacing. Never overwrite an approved baseline automatically
  because a run passed.
- Compare by case id and assertion, not by terminal text.
