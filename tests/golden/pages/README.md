# Pages

What a page shows, and what it only holds. The Python and the Rust version have to read the same text in a real browser (`tests/test_browser_element_mapping.py` and `crates/argus-adapters/tests/browser.rs`), because a test means what it meant before (specification C-01).

`text.json` has the page, a part that the page puts into a shadow tree, the texts that somebody can see on it (`shown`), and the texts that nobody can see (`hidden`).

```bash
python scripts/golden/export_pages.py --write   # take the page over from the Python test
python scripts/golden/export_pages.py --check   # exit 1 when that test has changed
```
