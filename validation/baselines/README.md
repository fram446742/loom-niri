# Baselines

No approved baseline is stored yet. Phase 1 will create the first one at a
pinned commit.

Baseline rules:

- One directory per commit: `baselines/<machine>/<full-or-short-commit>/`.
- Store `results.json`, `junit.xml`, `environment.json` and the binary/config
  hashes. Do not store full temp trees.
- A baseline is tied to a machine fingerprint and binary SHA-256.
- Review before replacing. Never overwrite an approved baseline automatically
  because a run passed.
- Compare by case id and assertion, not by terminal text.
