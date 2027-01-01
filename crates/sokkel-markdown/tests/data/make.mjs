// Writes commonmark.jsonl and random.jsonl: texts, and the trees that remark gives for them.
//
//   bun crates/sokkel-markdown/tests/data/make.mjs
//
// Bun gets the packages by itself. The random texts are the same for each run.
import { writeFileSync } from "node:fs";
import remarkGfm from "remark-gfm@4.0.1";
import remarkMath from "remark-math@6.0.0";
import remarkParse from "remark-parse@11.0.0";
import { unified } from "unified@11.0.5";

const SPEC = "https://spec.commonmark.org/0.31.2/spec.json";

// A node with its fields in a fixed form: no `position`, but `at` with the two offsets.
function plain(node) {
  const { position, data, children, ...fields } = node;
  const out = {};
  for (const [key, value] of Object.entries(fields)) out[key] = value ?? null;
  if (position) out.at = [position.start.offset, position.end.offset];
  if (children) out.children = children.map(plain);
  return out;
}

function write(file, reader, texts) {
  const lines = texts.map(({ name, text }) => JSON.stringify({ name, text, tree: plain(reader.parse(text)) }));
  writeFileSync(new URL(file, import.meta.url), `${lines.join("\n")}\n`);
}

const examples = await (await fetch(SPEC)).json();
write(
  "commonmark.jsonl",
  unified().use(remarkParse).use(remarkGfm),
  examples.map((e) => ({ name: `${e.example} ${e.section}`, text: e.markdown })),
);

// A small generator of random numbers (mulberry32), so that each run gives the same texts.
let state = 2027;
function random(limit) {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) % limit;
}
const one = (list) => list[random(list.length)];

const STARTS = [
  "- ", "  - ", "1. ", "2) ", "> ", ">", "    ", "\t", "# ", "## ", "```", "~~~", "$$", "---", "===",
  "| a | b |", "|---|:-:|", "| x |", "[^a]: ", "[a]: /u 't'", "[a]: <b c>", "<div>", "</div>", "<!--",
  "-->", "- [ ] ", "* ", "***", "", "", " ", "  ",
];
const WORDS = [
  "a", "b c", "*", "**", "_", "__", "~~", "~", "`", "``", "$", "$$", "[", "]", "(", ")", "[a]", "[a][]",
  "[x][a]", "![a]", "[^a]", "(/u)", '(<u v> "t")', "<b>", "</b>", "<http://e.org>", "http://e.org/a_b",
  "www.e.org.", "me@e.org", "&amp;", "&#35;", "\\", "\\*", "!", "  ", "\\|", "|", ".", "\u00e9", "\u201c", ":",
];

function line() {
  let text = "";
  for (let i = one([0, 0, 1, 1, 2]); i > 0; i--) text += one(STARTS);
  for (let i = random(7); i > 0; i--) text += one(WORDS) + one(["", " ", ""]);
  return text;
}
const texts = Array.from({ length: 1000 }, (_, i) => ({
  name: `random ${i + 1}`,
  text: Array.from({ length: 1 + random(6) }, line).join("\n"),
}));
write("random.jsonl", unified().use(remarkParse).use(remarkGfm).use(remarkMath), texts);
