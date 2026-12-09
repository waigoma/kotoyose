# Kotoyose mark

A mirrored K and a K drawn back to back (言寄せ, "bringing close"), held by a dot.

| File | Use |
| --- | --- |
| `kotoyose-mark-dark.svg` | The regular mark (32 px and up) on dark backgrounds |
| `kotoyose-mark-light.svg` | The regular mark on light backgrounds |
| `../console/brand/kotoyose.svg` | The small mark (16–32 px): favicons; follows the viewer's light or dark scheme |

The Console and the Child draw the small mark from `assets/console/js/components/brand-mark.js`, and the Child's tray from `child-app/src/mark.rs`.

Colours: K `#1fe5c4`, mirrored K `#f5f7fa`, dot `#a97bff` on dark; `#00a88e`, `#1f2633`, `#7c3aed` on light.
In the Child's tray the dot shows the connection state instead.

A README can switch the two regular files:

```html
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/kotoyose-mark-dark.svg">
  <img alt="Kotoyose" src="assets/brand/kotoyose-mark-light.svg" width="96">
</picture>
```
