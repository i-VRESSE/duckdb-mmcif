# mmcif

Read and edit [mmCIF](https://mmcif.wwpdb.org/) (PDBx) files, the standard format of the Protein Data Bank.

This crate is in development, and the API can still change. This release candidate contains only the tokenizer.
The category index, the PDBx dictionary lookup and the write support come next. The goal is to change a file
without a change to the bytes that you did not edit: comments, spacing and quotes stay as they are.

The crate is the Rust port of the CIF code in the [mmcif extension for DuckDB](https://github.com/i-VRESSE/duckdb-mmcif).

```rust
use mmcif::Tokenizer;

let text = b"1 'two words' ? # comment";
let values: Vec<_> = Tokenizer::new(text)
    .map(|token| (!token.is_null()).then(|| token.value()))
    .collect();

assert_eq!(values, [Some(&b"1"[..]), Some(&b"two words"[..]), None]);
```

The tokenizer accepts text that is not valid CIF, and text that is not UTF-8. It never fails: it returns the tokens
that it can find.

## License

Apache-2.0
