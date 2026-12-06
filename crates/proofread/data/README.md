# Proofreading data

Compressed with `gzip -9 -n` and embedded with `include_bytes!`.

| File | What | Source | Licence |
|---|---|---|---|
| `fr_tokenizer.bin.gz`, `fr_rules.bin.gz` | French grammar | LanguageTool 5.2 rules plus Soflution agreement rules, compiled with the nlprule fork | LGPL 2.1 (LanguageTool data) |
| `en_tokenizer.bin.gz`, `en_rules.bin.gz` | English grammar | LanguageTool 5.2 rules, compiled with the nlprule fork | LGPL 2.1 (LanguageTool data) |
| `fr.aff.gz`, `fr.dic.gz` | French spelling | Dicollecte 7.7, from the LibreOffice dictionaries repository | MPL 2.0, see `README_dict_fr.txt` |
| `en_US.aff.gz`, `en_US.dic.gz` | English spelling | SCOWL 2020.12.07 | see `README_en_US.txt` |

## Rebuilding the grammar binaries

The binaries are bincode and only load with the nlprule revision pinned in
`../Cargo.toml`. When that revision changes, rebuild them:

1. Clone `github.com/Soflutionltd/nlprule` at the pinned revision.
2. Follow `build/README.md` there to make the build directory for `fr` and
   `en` (LanguageTool 5.2 archive, OpenNLP models from Maven Central). For
   French, `make_build_dir.py` merges `build/extra/fr/grammar.xml`.
3. Run `cargo run --release --features compile,bin --bin compile` for each
   language, then `--bin test` to check the rules against their examples.
4. Compress each output with `gzip -9 -n` and replace the files here.
