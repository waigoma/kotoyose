// The Kotoyose mark: a mirrored K and a K drawn back to back (言寄せ, "bringing close"), held by a dot.
// This is the small cut for 16–32 px (heavier strokes, larger dot). Colours come from the
// --brand-* tokens. The same markup is pasted into the pages that have no script (the login page,
// the Child's index.html) and the same geometry is drawn by the Child's tray (child-app/src/mark.rs);
// tests/brand_mark.mjs keeps them in step.
import { svgEl } from "../core/dom.js";

const STROKE = 9;
const MIRRORED = "M24.5 6V58M24.5 32L4.5 9M24.5 32L4.5 55";
const K = "M39.5 6V58M39.5 32L59.5 9M39.5 32L59.5 55";
const DOT = 8;
/** Clear space around the dot, cut out of the strokes so it reads on any background. */
const CUT = DOT + 2.5;
const MASK_ID = "brand-mark-cut";

const strokes = { fill: "none", "stroke-width": STROKE, "stroke-linecap": "round", "stroke-linejoin": "round", mask: `url(#${MASK_ID})` };

/** The mark as markup, for pages without script. */
export function brandMarkMarkup() {
  const attrs = (props) => Object.entries(props).map(([key, value]) => ` ${key}="${value}"`).join("");
  return `<svg class="brand-mark" viewBox="0 0 64 64" aria-hidden="true" focusable="false">`
    + `<mask id="${MASK_ID}"><rect width="64" height="64" fill="#fff"/><circle cx="32" cy="32" r="${CUT}"/></mask>`
    + `<g${attrs(strokes)}><path class="brand-mark-mirrored" d="${MIRRORED}"/><path class="brand-mark-k" d="${K}"/></g>`
    + `<circle class="brand-mark-dot" cx="32" cy="32" r="${DOT}"/></svg>`;
}

/** The mark as an element. */
export function brandMark() {
  return svgEl("svg", { class: "brand-mark", viewBox: "0 0 64 64", "aria-hidden": "true", focusable: "false" },
    svgEl("mask", { id: MASK_ID },
      svgEl("rect", { width: 64, height: 64, fill: "#fff" }),
      svgEl("circle", { cx: 32, cy: 32, r: CUT })),
    svgEl("g", strokes,
      svgEl("path", { class: "brand-mark-mirrored", d: MIRRORED }),
      svgEl("path", { class: "brand-mark-k", d: K })),
    svgEl("circle", { class: "brand-mark-dot", cx: 32, cy: 32, r: DOT }));
}
