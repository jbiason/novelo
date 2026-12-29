// Small conveniences. Everything works without them.

import { textLength } from "./length.js";

/** Shows how many characters are left, and stops texts that are too long. */
function count(form) {
  const text = form.querySelector("textarea");
  const left = form.dataset.limit - textLength(text.value.replace(/^\n+|\s+$/g, ""));
  const counter = form.querySelector(".counter");
  counter.textContent = left;
  counter.classList.toggle("over", left < 0);
  // A longer note written by hand can keep its text.
  form.querySelector("button").disabled = left < 0 && text.value !== text.defaultValue;
}

/** Where the map was before it was drawn again. */
let position = null;

function showSelected(map) {
  const selected = map.querySelector("[aria-current]");
  if (position) {
    map.scrollTo(position.left, position.top);
    position = null;
  } else {
    // Its top is where the thread starts, but not the left side.
    const box = selected.getBoundingClientRect();
    const middle = box.left + box.width / 2 - map.getBoundingClientRect().left;
    map.scrollTo(middle - map.clientWidth / 2, 0);
  }
  selected.scrollIntoView({ block: "nearest", inline: "nearest" });
}

function prepare(element) {
  element.querySelectorAll("form[data-limit]").forEach(count);
  // To continue writing, and not to write before what is there.
  element.querySelectorAll("textarea").forEach((text) => {
    text.setSelectionRange(text.value.length, text.value.length);
  });
  element.querySelector(".highlight")?.scrollIntoView({ block: "nearest" });
  element.querySelectorAll(".map").forEach(showSelected);
}

function isUnsaved(form) {
  const text = form.querySelector("textarea");
  if (!text) return false;
  const fields = [text, form.querySelector("[name=title]")];
  return "unsaved" in text.dataset || fields.some((field) => field.value !== field.defaultValue);
}

function unsavedForms(element) {
  return [...element.querySelectorAll("form")].filter(isUnsaved);
}

document.addEventListener("input", ({ target }) => {
  const form = target.closest("form[data-limit]");
  if (form) count(form);
});

// Enter goes from the title to the text, instead of saving the note.
document.addEventListener("keydown", (event) => {
  if (event.key !== "Enter" || event.ctrlKey || event.isComposing) return;
  if (!event.target.matches("form[data-limit] [name=title]")) return;
  event.preventDefault();
  event.target.form.querySelector("textarea").focus();
});

// Ctrl+Enter saves the note, from any of its fields.
document.addEventListener("keydown", (event) => {
  if (event.key !== "Enter" || !event.ctrlKey || event.isComposing) return;
  if (!event.target.matches("textarea, input")) return;
  const form = event.target.closest("form[data-limit]");
  if (!form) return;
  event.preventDefault();
  // Unlike submitting the form, this does nothing while the button is disabled.
  form.querySelector("button").click();
});

document.addEventListener("change", ({ target }) => {
  if (target.matches("[data-submit]")) target.form.requestSubmit();
});

// Clicking anywhere on a card expands it, unless it does something else.
document.addEventListener("click", ({ target }) => {
  const isOther = target.closest("a, button, input, textarea, label, form");
  if (isOther || !getSelection().isCollapsed) return;
  target.closest(".card")?.querySelector(".expand")?.click();
});

addEventListener("beforeunload", (event) => {
  if (unsavedForms(document).length > 0) event.preventDefault();
});

document.addEventListener("htmx:beforeSwap", ({ detail }) => {
  const map = detail.target.querySelector(".thread .map, :scope > .map");
  position = map && { left: map.scrollLeft, top: map.scrollTop };
});

document.addEventListener("htmx:load", ({ detail }) => prepare(detail.elt));

document.addEventListener("htmx:confirm", (event) => {
  const { elt, target } = event.detail;
  if ("discard" in elt.dataset) return;
  const lost = unsavedForms(target).filter((form) => form !== elt);
  if (lost.length > 0 && !confirm("Discard what you wrote and didn't save?")) {
    event.preventDefault();
  }
});

const failure = document.getElementById("failure");
for (const name of ["htmx:sendError", "htmx:responseError"]) {
  document.addEventListener(name, () => (failure.hidden = false));
}
document.addEventListener("htmx:afterSwap", () => (failure.hidden = true));
