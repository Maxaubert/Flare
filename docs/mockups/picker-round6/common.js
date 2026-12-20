// Shared harness for the round 6 tab pickers: theme tokens, sample tabs, brand art helpers, and the page (picker at
// 1x and 2x, caption, theme toggle). Each variant file sets window.VARIANT and loads this.
(function () {
  // Real tokens from crates/flare-theme/tests/fixtures/chrome_presets.json (pt-default, peach, tokyonight), mapped
  // --p-<name> to --<name> without dashes. accentink (text in the accent) is accent-hi; on Peach it is accent-hi mixed 20%
  // toward text, so a picked digit keeps 4.5:1 on the accent-tinted row (4.1:1 before). sh is the window shadow.
  const THEMES = {
    dark: { name: "PT Default", light: false,
      ground: "#171717", sideflat: "#1f1f1e", secondary: "#0d0d0d", control: "#1e1e1d",
      text: "#dedacf", textsoft: "#c2bfb5", dim: "#929089", dim2: "#716f6a",
      accent: "#fe8f34", accenthi: "#f6a25b", accentink: "#f6a25b", onaccent: "#0b0b0f", icon: "#929089",
      hover: "#ffffff0f", hoverhi: "#ffffff1c", divider: "#ffffff12", line: "#ffffff17", sh: "rgba(0,0,0,.42)" },
    light: { name: "Peach (light)", light: true,
      ground: "#fdeee3", sideflat: "#f5e6db", secondary: "#eddfd5", control: "#ecdcd1",
      text: "#3e2a20", textsoft: "#59453b", dim: "#6a5950", dim2: "#665952",
      accent: "#ba5b29", accenthi: "#9b4f27", accentink: "color-mix(in srgb,#9b4f27 80%,#3e2a20)", onaccent: "#ffffff", icon: "#604d43",
      hover: "#00000012", hoverhi: "#0000001f", divider: "#00000026", line: "#0000002b", sh: "rgba(60,30,10,.28)" },
    tokyonight: { name: "Tokyo Night", light: false,
      ground: "#1a1b26", sideflat: "#21222e", secondary: "#101119", control: "#20212d",
      text: "#c0caf5", textsoft: "#a9b2d8", dim: "#8188a6", dim2: "#71768d",
      accent: "#7aa2f7", accenthi: "#8cacf7", accentink: "#8cacf7", onaccent: "#0b0b0f", icon: "#8188a6",
      hover: "#ffffff0f", hoverhi: "#ffffff1c", divider: "#ffffff12", line: "#ffffff17", sh: "rgba(0,0,0,.42)" },
  };
  const Q = new URLSearchParams(location.search);
  const key = THEMES[Q.get("theme")] ? Q.get("theme") : "dark";
  const T = THEMES[key];
  const root = document.documentElement;
  for (const [k, v] of Object.entries(T)) if (typeof v === "string" && k !== "name") root.style.setProperty("--" + k, v);
  root.dataset.light = T.light ? "1" : "0";
  root.dataset.theme = key;
  // Flame tones. Dark themes: accent body under the accent-hi tongue. Light themes swap them, so the darker tone carries
  // the outline and the small cursor flame keeps 3:1 on a picked-row fill (Peach: 3.7:1 instead of 2.8:1).
  root.style.setProperty("--flame1", T.light ? "var(--accenthi)" : "var(--accent)");
  root.style.setProperty("--flame2", T.light ? "var(--accent)" : "var(--accenthi)");

  // No state on purpose: every tab takes the words.
  const TABS = [
    { n: 1, name: "api-server", agent: "codex" },
    { n: 2, name: "docs-site", agent: "claude" },
    { n: 3, name: "billing-service-migration-long-name", agent: "claude" },
    { n: 4, name: "scratch", agent: "agy" },
    { n: 5, name: "flare", agent: "claude" },
  ];
  // ?pick=N (1 to 5) moves the pick, to check the first row, the long name and the last row over a watermark.
  const pick = [1, 2, 3, 4, 5].includes(+Q.get("pick")) ? +Q.get("pick") : 2;
  TABS.forEach(t => { t.picked = t.n === pick; });
  const A = window.FLARE_ART;
  const AGY = ["#15aabf", "#40c057", "#94d82d", "#fab005", "#fd7e14", "#fa5252", "#e64980", "#be4bdb", "#7950f2", "#4c6ef5"];

  const H = {
    T, TABS,
    // The app mark (mark.slint AppMark path, viewbox 217 232 818 818). Theme tones only, never the artwork's orange
    // and gold. tone: "duo" = accent flame under the accent-hi golden flame; "accent" = one shape in the accent;
    // "ink" = one shape in Theme.icon, exactly as the title bar's AppMark.
    flame(size, o = {}) {
      const tone = o.tone || "duo";
      const f1 = tone === "ink" ? "var(--icon)" : "var(--flame1)";
      const two = tone === "duo" ? `<path d="${A.gold}" fill="var(--flame2)"/>` : "";
      const cls = o.cls ? ` class="${o.cls}"` : "";
      return `<svg${cls} width="${size}" height="${size}" viewBox="217 232 818 818" aria-hidden="true" style="display:block;flex:none">` +
        `<path d="${A.flame}" fill="${f1}"/>${two}</svg>`;
    },
    // The agent marks (tabmark.slint AgentIcon). mode "brand": Clawd and agy keep their own colours, Codex takes the
    // ink. mode "tint": all three in one theme colour (CSS color, default Theme.icon); agy's ten arch stripes step
    // in opacity so the arch still reads as one shape.
    agent(kind, size = 14, mode = "brand") {
      const tint = mode === "tint";
      const box = (svg) => `<span class="ag ag-${mode}" style="width:${size}px;height:${size}px">${svg}</span>`;
      if (kind === "claude") return box(`<svg width="${size}" height="${size}" viewBox="0.5 -2.5 17 17"><path d="${A.clawd}" fill="${tint ? "currentColor" : "#d77757"}"/></svg>`);
      if (kind === "codex") return box(`<svg width="${size - 1}" height="${size - 1}" viewBox="0 0 24 24"><path d="${A.openai}" fill="currentColor"/></svg>`);
      return box(`<svg width="${size}" height="${size}" viewBox="-0.5 -1.5 11 11">${A.agy.map((d, i) =>
        `<path d="${d}" fill="${tint ? "currentColor" : AGY[i]}"${tint ? ` fill-opacity="${(0.55 + i * 0.05).toFixed(2)}"` : ""}/>`).join("")}</svg>`);
    },
    name(t) { return `<span class="nm" title="${t.name}">${t.name}</span>`; },
    dg(t, w = 8) { return `<span class="dg" style="width:${w}px">${t.n}</span>`; },
  };
  window.H = H;

  function page() {
    const V = window.VARIANT;
    document.title = `Picker ${V.no}: ${V.name} (${T.name})`;
    const pk = V.render(H);
    const p = Q.get("pick") ? `&pick=${pick}` : "";
    const themeLinks = Object.entries(THEMES)
      .map(([k, t]) => `<a href="?theme=${k}${p}" aria-current="${k === key}">${t.name}</a>`).join("");
    document.body.innerHTML =
      `<a class="back" href="index.html?theme=${key}">All variants</a>` +
      `<nav class="seg" aria-label="Theme">${themeLinks}</nav>` +
      `<main class="stage"><div class="shot"><div class="pk-host">${pk}</div><span class="tag">1x</span></div>` +
      `<div class="shot"><div class="pk-host x2">${pk}</div><span class="tag">2x</span></div></main>` +
      `<p class="cap"><b>${V.no} ${V.name}.</b> ${V.line} <span style="opacity:.7">(${T.name})</span></p>`;
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", page); else page();
})();
