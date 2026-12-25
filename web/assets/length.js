// The same as `text_length` in the core, which is the one that decides. Both
// are tested with the examples in core/tests/lengths.json.

const segmenter = new Intl.Segmenter();

function characters(text) {
  let count = 0;
  for (const _ of segmenter.segment(text)) count++;
  return count;
}

function urlEnd(text, start, inLink) {
  let open = 0;
  for (let position = start; position < text.length; position++) {
    const c = text[position];
    if (/\s/.test(c)) return position;
    if (!inLink) continue;
    if (c === "(") open++;
    if (c === ")" && open-- === 0) return position;
  }
  return text.length;
}

/** The number of characters in a text, not counting URLs. */
export function textLength(text) {
  let length = 0;
  let from = 0;
  for (;;) {
    const found = text.slice(from).search(/https?:\/\//);
    if (found < 0) return length + characters(text.slice(from));
    const before = text.slice(from, from + found);
    length += characters(before);
    from = urlEnd(text, from + found, /\]\(<?$/.test(before));
  }
}
