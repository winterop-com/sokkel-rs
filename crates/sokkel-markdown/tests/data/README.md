# Test data

Each line of a file is a text and the tree that
[remark](https://github.com/remarkjs/remark) gives for it. `make.mjs` writes the
files.

- `commonmark.jsonl` has the 652 examples of the
  [CommonMark specification](https://spec.commonmark.org/0.31.2/), version
  0.31.2, by John MacFarlane. Their license is
  [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
- `random.jsonl` has 1,000 texts from parts of Markdown in a random sequence.

`../trees.rs` compares the trees. It has a list of the texts for which the tree
is different.
