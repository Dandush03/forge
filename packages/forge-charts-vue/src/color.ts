/**
 * The legend's colour overrides, and the guard that keeps them out of the CSS
 * they are written into.
 *
 * Ported from `forge-charts::chart`'s `is_hex_color` / `soften_hex`.
 */

/**
 * True for `#?[0-9a-f]{3}` or `#?[0-9a-f]{6}` — exactly what a native
 * `<input type="color">` emits.
 *
 * **This is a write gate, not a formatting nicety.** The value ends up
 * interpolated into an inline `style="…"`, so anything that is not a colour is a
 * CSS-injection payload. A synthetic `input` event carries whatever text its
 * sender chose, and an extension can dispatch one.
 */
export function isHexColor(s: string): boolean {
  const h = s.trim().replace(/^#/, '')
  return (h.length === 3 || h.length === 6) && /^[0-9a-fA-F]+$/.test(h)
}

/**
 * The same colour at 45% alpha, for the gradient's fill stop.
 *
 * Hand-derived rather than `color-mix()`, which is not supported widely enough to
 * be the only path to a fill. Anything unparseable passes through untouched — the
 * caller has already gated on {@link isHexColor}, so this is the second lock.
 */
export function softenHex(hex: string): string {
  const h = hex.trim().replace(/^#/, '')
  const parts =
    h.length === 3
      ? [h.slice(0, 1).repeat(2), h.slice(1, 2).repeat(2), h.slice(2, 3).repeat(2)]
      : h.length === 6
        ? [h.slice(0, 2), h.slice(2, 4), h.slice(4, 6)]
        : null
  if (parts === null || !/^[0-9a-fA-F]+$/.test(h)) {
    return hex
  }
  return `rgba(${parts.map((p) => parseInt(p, 16)).join(', ')}, 0.45)`
}

/**
 * The root element's inline style: the height variable, plus a pair of CSS
 * variables for every overridden series.
 *
 * Re-validated here even though the write path already gated: a denylist of one
 * checkpoint is one bug away from an injection, and this is the read path that
 * actually reaches the DOM.
 */
export function rootStyle(height: number, overrides: ReadonlyMap<string, string>): string {
  let style = `--charts-height: ${height}px;`
  for (const [colorClass, hex] of overrides) {
    if (!isHexColor(hex)) {
      continue
    }
    style += ` --charts-series-${colorClass}: ${hex};`
    style += ` --charts-series-${colorClass}-soft: ${softenHex(hex)};`
  }
  return style
}
