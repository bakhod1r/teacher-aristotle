// Teacher Aristotle — Mastery Learning Studio Frontend

// ---------- Preferences (SQLite is the source of truth; localStorage is a boot cache) ----------

const prefs = (() => {
  const TYPES = {
    theme: "s", read_font: "s", read_size: "n", read_margin: "n", read_bold: "b", bionic: "b",
    focus: "b", sidebar_collapsed: "b", inspector_width: "n", inspector_min: "b", collapsed_courses: "a",
  };
  const mem = {};
  const pending = {};
  let timer = null;
  let errorShown = false;
  let quiet = 0;

  const cacheKey = (k) => `aristotle_${k}`;
  const encode = (v) => (typeof v === "boolean" ? (v ? "1" : "0") : Array.isArray(v) ? JSON.stringify(v) : String(v));
  function decode(key, raw) {
    if (raw === null || raw === undefined) return undefined;
    const t = TYPES[key];
    if (t === "b") return raw === "1";
    if (t === "n") { const n = Number(raw); return Number.isFinite(n) ? n : undefined; }
    if (t === "a") {
      try { const a = JSON.parse(raw); return Array.isArray(a) ? a.filter((x) => typeof x === "string") : undefined; } catch { return undefined; }
    }
    return String(raw);
  }
  // Accept only values of the expected type from the server.
  function coerce(key, v) {
    const t = TYPES[key];
    if (t === "b") return typeof v === "boolean" ? v : v === 1 || v === "1" ? true : v === 0 || v === "0" ? false : undefined;
    if (t === "n") { const n = Number(v); return v !== null && v !== "" && Number.isFinite(n) ? n : undefined; }
    if (t === "a") return Array.isArray(v) ? v.filter((x) => typeof x === "string") : undefined;
    if (t === "s") return typeof v === "string" ? v : undefined;
    return undefined;
  }
  function cacheWrite(key, value) {
    try {
      if (value === null || value === undefined) localStorage.removeItem(cacheKey(key));
      else localStorage.setItem(cacheKey(key), encode(value));
    } catch { /* storage unavailable: memory only */ }
  }

  // Seed memory from the cache so the first render matches the pre-paint head script.
  for (const key of Object.keys(TYPES)) {
    try {
      const v = decode(key, localStorage.getItem(cacheKey(key)));
      if (v !== undefined) mem[key] = v;
    } catch { /* ignore */ }
  }
  const localSnapshot = { ...mem };

  function send(body, keepalive) {
    return fetch("/api/prefs", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
      keepalive: Boolean(keepalive),
    }).then((res) => {
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
    });
  }
  function fail() {
    if (errorShown) return;
    errorShown = true;
    showToast("Could not save settings", true);
  }
  function flush(keepalive = false) {
    clearTimeout(timer);
    timer = null;
    const keys = Object.keys(pending);
    if (!keys.length) return Promise.resolve();
    const batch = {};
    for (const k of keys) { batch[k] = pending[k]; delete pending[k]; }
    return send({ prefs: batch }, keepalive).catch(() => {
      // Keep local state; re-queue (without clobbering newer changes) so the next change retries.
      for (const k of keys) if (!(k in pending)) pending[k] = batch[k];
      fail();
    });
  }
  function schedule() {
    clearTimeout(timer);
    timer = setTimeout(() => flush(false), 400);
  }

  const api_ = {
    get(key, fallback) {
      return key in mem ? mem[key] : fallback;
    },
    // value === null deletes the key.
    set(key, value) {
      if (!(key in TYPES)) return;
      const del = value === null || value === undefined;
      if (del ? !(key in mem) && !(key in pending) : JSON.stringify(mem[key]) === JSON.stringify(value)) return;
      if (del) delete mem[key];
      else mem[key] = value;
      cacheWrite(key, del ? null : value);
      if (quiet) return;
      pending[key] = del ? null : value;
      schedule();
    },
    // Run fn so that prefs.set only updates memory + cache (no server write).
    quietly(fn) {
      quiet++;
      try { return fn(); } finally { quiet--; }
    },
    async load() {
      let server;
      try {
        const res = await fetch("/api/prefs");
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const data = await res.json();
        server = data && typeof data.prefs === "object" && data.prefs ? data.prefs : {};
      } catch {
        return false; // offline / older backend: keep working from the cache
      }
      const keys = Object.keys(server);
      if (!keys.length) {
        // First run after this feature: migrate whatever the cache held.
        if (Object.keys(localSnapshot).length) {
          for (const k of Object.keys(localSnapshot)) pending[k] = localSnapshot[k];
          flush(false);
        }
        return true;
      }
      for (const key of keys) {
        const v = coerce(key, server[key]);
        if (v === undefined) continue;
        mem[key] = v;
        cacheWrite(key, v);
      }
      return true;
    },
    // Clears everything (not used by the reading panel, which resets only its own keys).
    async reset() {
      for (const k of Object.keys(mem)) { delete mem[k]; cacheWrite(k, null); }
      for (const k of Object.keys(pending)) delete pending[k];
      clearTimeout(timer);
      try {
        const res = await fetch("/api/prefs", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ reset: true }),
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
      } catch { fail(); }
    },
    flushNow: () => flush(true),
  };
  window.addEventListener("pagehide", () => flush(true));
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") flush(true);
  });
  return api_;
})();

const state = {
  dashboard: null,
  providers: null,
  currentCourse: null,
  collapsedCourses: loadCollapsedCourses(),
  openCatalogs: null, // Set of open catalog ids (accordion); null = not initialised yet
  chatPending: new Map(), // slug -> { text, unitId, unitCode } of the request in flight (one per course)
  chatDrafts: new Map(), // `${slug}:${unitId}` -> unsent text of the chat box (one per thread)
  chatView: new Map(), // slug -> "unit" | "all" (default "unit")
  viewedUnit: new Map(), // slug -> unit id kept on screen after an automatic advance (absent = follows the focus)
  openSeq: 0, // bumps on every course open; a late response for an older open is dropped
  bionicMode: false,
  focusMode: false,
  pomoMode: "focus",
  pomoDurationMin: 25,
  pomoSeconds: 25 * 60,
  pomoRunning: false,
  pomoInterval: null,
  pomoEndAt: 0,
  pomoWarned: false,
  pomoCourseSlug: "",
  pomoBaseTitle: "",
  obStep: 1,
  obBusy: false,
  outlineBusy: new Set(), // course slugs whose outline is being generated right now
  splitBusy: new Set(), // "slug:moduleNo" whose units are being generated right now
  undoBusy: new Set(), // course slugs with an undo-grade request in flight
  editMsg: null, // { slug, id, text, canResend, busy } the learner's message being edited
  sysLines: new Map(), // slug -> [{ afterId, text }] client-only chat lines (not saved by the server), keyed by message id
  masteredUnits: new Set(), // "slug:unitCode" just mastered in this session
  doneModules: new Set(), // "slug:moduleNo" just completed in this session
  mapFlash: null, // { slug, unit } pending highlight of the new focus unit
  mapDot: false, // Skill Map tab has news while another tab is open
};

// ---------- Utilities ----------

function $(id) {
  return document.getElementById(id);
}

function escapeHtml(str) {
  return String(str ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function applyBionicToHtml(html) {
  if (!state.bionicMode) return html;
  const tpl = document.createElement("template");
  tpl.innerHTML = html;

  const walk = (node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      const text = node.nodeValue || "";
      if (!text.trim()) return;
      const frag = document.createDocumentFragment();
      // Split preserving whitespace and punctuation; handles Latin, Cyrillic, Uzbek apostrophes
      const parts = text.split(/([A-Za-zÀ-ÖØ-öø-ÿА-Яа-яЁёЎўҚқҒғҲҳ]+(?:'[A-Za-zÀ-ÖØ-öø-ÿ]+)?)/g);
      for (const part of parts) {
        if (!part) continue;
        if (/^[A-Za-zÀ-ÖØ-öø-ÿА-Яа-яЁёЎўҚқҒғҲҳ]/.test(part) && part.length >= 2) {
          const splitAt = part.length <= 3 ? 1 : Math.ceil(part.length * 0.45);
          const b = document.createElement("b");
          b.className = "bionic-lead";
          b.textContent = part.slice(0, splitAt);
          frag.appendChild(b);
          frag.appendChild(document.createTextNode(part.slice(splitAt)));
        } else {
          frag.appendChild(document.createTextNode(part));
        }
      }
      node.parentNode?.replaceChild(frag, node);
      return;
    }
    if (node.nodeType === Node.ELEMENT_NODE) {
      const tag = node.tagName;
      if (tag === "CODE" || tag === "PRE" || tag === "B" || tag === "STRONG") return;
      Array.from(node.childNodes).forEach(walk);
    }
  };

  Array.from(tpl.content.childNodes).forEach(walk);
  return tpl.innerHTML;
}

// Markdown subset for tutor replies. The text is escaped first, so the model can never emit raw
// HTML; every tag below is produced by this function. Private-use characters (U+E000-U+E003) are
// reserved for placeholders and removed from the input.
function renderMarkdown(raw) {
  const src = escapeHtml(String(raw || "").replace(/[-]/g, ""));
  const blocks = [];
  // Fenced code goes to placeholders so no other rule ever touches it.
  const text = src.replace(/```([\s\S]*?)```/g, (_, code) => {
    const cleaned = code.replace(/^[a-zA-Z0-9_+#.-]*\n/, "");
    if (!cleaned.trim()) return "\n";
    blocks.push(`<pre><code>${cleaned}</code></pre>`);
    return `\n${blocks.length - 1}\n`;
  });

  // ----- inline: code, links, bold, strike, italic -----
  const emphasis = (s) =>
    s
      .replace(/\*\*(?=\S)(.+?)\*\*(?!\*)/g, "<strong>$1</strong>")
      .replace(/(^|[^_\w])__(?=\S)(.+?)__(?![_\w])/g, "$1<strong>$2</strong>")
      .replace(/~~(?=\S)([^~\n]+?)~~/g, "<del>$1</del>")
      // The marker must hug the text and not sit inside a word: "2 * 3 * 4" and snake_case stay.
      .replace(/(^|[^*\w])\*(?![\s*])([^*\n]*[^*\s])\*(?![*\w])/g, "$1<em>$2</em>")
      .replace(/(^|[^\w])_(?![\s_])([^_\n]*[^_\s])_(?!\w)/g, "$1<em>$2</em>");
  const inline = (s) => {
    const parked = [];
    const park = (html) => `${parked.push(html) - 1}`;
    let t = s.replace(/`([^`\n]+)`/g, (_, code) => park(`<code>${code}</code>`));
    // Only http(s) links; everything else stays as text. The URL is already escaped.
    t = t.replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, label, url) =>
      park(`<a href="${url}" target="_blank" rel="noopener noreferrer">${emphasis(label)}</a>`)
    );
    t = t.replace(/(^|[\s(])(https?:\/\/[^\s<\uE002\uE003]*[^\s<).,;:!?\uE002\uE003])/g, (_, lead, url) =>
      lead + park(`<a href="${url}" target="_blank" rel="noopener noreferrer">${url}</a>`)
    );
    t = emphasis(t);
    for (let i = 0; i < 3 && t.includes(""); i++) {
      t = t.replace(/(\d+)/g, (_, n) => parked[Number(n)]);
    }
    return t;
  };

  // ----- blocks -----
  const out = [];
  let para = [];
  let quote = null; // array of lines, "" separates paragraphs
  let list = null; // { stack: [{ indent, list: { tag, start, items } }] }

  const flushPara = () => {
    if (para.length) out.push(`<p>${para.join("<br/>")}</p>`);
    para = [];
  };
  const flushQuote = () => {
    if (!quote) return;
    const paras = [];
    let cur = [];
    for (const l of quote) {
      if (l === "") {
        if (cur.length) paras.push(cur);
        cur = [];
      } else cur.push(inline(l));
    }
    if (cur.length) paras.push(cur);
    out.push(`<blockquote>${paras.map((p) => `<p>${p.join("<br/>")}</p>`).join("")}</blockquote>`);
    quote = null;
  };
  const renderList = (l) => {
    const attr = l.tag === "ol" && l.start !== 1 ? ` start="${l.start}"` : "";
    const items = l.items
      .map((it) => `<li${it.task ? ' class="task"' : ""}>${it.html}${it.sub ? renderList(it.sub) : ""}</li>`)
      .join("");
    return `<${l.tag}${attr}>${items}</${l.tag}>`;
  };
  const flushList = () => {
    if (list) out.push(renderList(list.stack[0].list));
    list = null;
  };
  const flushAll = () => {
    flushPara();
    flushQuote();
    flushList();
  };
  const itemHtml = (content) => {
    const m = /^\[( |x|X)\] +(.*)$/.exec(content);
    if (!m) return { html: inline(content), task: false };
    const done = m[1] !== " ";
    const box = `<span class="task-box" role="img" aria-label="${done ? "done" : "not done"}">${done ? "☑" : "☐"}</span> `;
    return { html: box + inline(m[2]), task: true };
  };
  const addItem = (indent, tag, start, content) => {
    flushPara();
    flushQuote();
    if (list && list.stack.length === 1 && list.stack[0].list.tag !== tag && indent <= list.stack[0].indent) flushList();
    if (!list) list = { stack: [{ indent, list: { tag, start, items: [] } }] };
    const st = list.stack;
    while (st.length > 1 && indent < st[st.length - 1].indent) st.pop();
    let top = st[st.length - 1];
    if (indent > top.indent && top.list.items.length) {
      const sub = { tag, start, items: [] };
      top.list.items[top.list.items.length - 1].sub = sub;
      top = { indent, list: sub };
      st.push(top);
    }
    top.list.items.push(itemHtml(content));
  };

  const splitRow = (line) => {
    let t = line.trim();
    if (t.startsWith("|")) t = t.slice(1);
    if (t.endsWith("|") && !t.endsWith("\\|")) t = t.slice(0, -1);
    const cells = [];
    let cur = "";
    for (const part of t.split("|")) {
      if (cur) cur += "|" + part;
      else cur = part;
      if (cur.endsWith("\\")) {
        cur = cur.slice(0, -1);
        continue;
      }
      cells.push(cur.trim());
      cur = "";
    }
    if (cur) cells.push(cur.trim());
    return cells;
  };
  const SEP_ROW = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

  const lines = text.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const trimmed = line.trim();
    const indent = line.length - line.replace(/^[ \t]+/, "").length + (line.match(/^\t+/) || [""])[0].length * 3;
    let m;
    if (!trimmed) {
      flushAll();
    } else if ((m = /^(\d+)$/.exec(trimmed))) {
      flushAll();
      out.push(m[0]);
    } else if ((m = /^(#{1,6})\s+(.+?)(?:\s+#+)?$/.exec(trimmed))) {
      flushAll();
      const tag = m[1].length <= 2 ? "h2" : "h3";
      out.push(`<${tag}>${inline(m[2])}</${tag}>`);
    } else if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed.replace(/\s+/g, ""))) {
      flushAll();
      out.push("<hr/>");
    } else if ((m = /^&gt; ?(.*)$/.exec(trimmed))) {
      flushPara();
      flushList();
      (quote = quote || []).push(m[1].trim());
    } else if (trimmed.includes("|") && i + 1 < lines.length && SEP_ROW.test(lines[i + 1]) && lines[i + 1].includes("|")) {
      flushAll();
      const head = splitRow(trimmed);
      const aligns = splitRow(lines[i + 1]).map((c) => (/^:-+:$/.test(c) ? "center" : /-:$/.test(c) ? "right" : /^:-/.test(c) ? "left" : ""));
      const rows = [];
      let j = i + 2;
      while (j < lines.length && lines[j].trim() && lines[j].includes("|") && !/^/.test(lines[j].trim())) {
        rows.push(splitRow(lines[j]));
        j++;
      }
      const cell = (tag, c, k) => `<${tag}${aligns[k] ? ` style="text-align:${aligns[k]}"` : ""}>${inline(c || "")}</${tag}>`;
      const thead = `<thead><tr>${head.map((c, k) => cell("th", c, k)).join("")}</tr></thead>`;
      const tbody = rows.length
        ? `<tbody>${rows.map((r) => `<tr>${head.map((_, k) => cell("td", r[k], k)).join("")}</tr>`).join("")}</tbody>`
        : "";
      out.push(`<div class="md-table"><table>${thead}${tbody}</table></div>`);
      i = j - 1;
    } else if ((m = /^[ \t]*[-*+•] +(.+)$/.exec(line))) {
      addItem(indent, "ul", 1, m[1].trim());
    } else if ((m = /^[ \t]*(\d{1,9})[.)] +(.+)$/.exec(line))) {
      addItem(indent, "ol", Number(m[1]), m[2].trim());
    } else if (list && indent >= 2 && !para.length) {
      // A wrapped line that belongs to the last list item.
      const st = list.stack;
      const items = st[st.length - 1].list.items;
      items[items.length - 1].html += `<br/>${inline(trimmed)}`;
    } else {
      flushQuote();
      flushList();
      para.push(inline(trimmed));
    }
  }
  flushAll();
  const html = out.join("").replace(/(\d+)/g, (_, n) => blocks[Number(n)] || "");
  return applyBionicToHtml(html);
}

let toastTimer = null;
function showToast(msg, isError = false) {
  const el = $("toast");
  el.textContent = msg;
  el.classList.toggle("error", isError);
  el.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), 3600);
}

async function api(path, options = {}) {
  const res = await fetch(path, {
    headers: { "Content-Type": "application/json" },
    ...options,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) {
    const err = new Error(data.error || `Request failed (${res.status})`);
    err.status = res.status;
    throw err;
  }
  return data;
}

// Mirrors the [data-theme] blocks in styles.css (swatch preview only; the real values live in CSS).
const THEMES = [
  { id: "violet", name: "Violet Studio", bg: "#FAF5FF", primary: "#7C3AED" },
  { id: "midnight", name: "Midnight", bg: "#0B1020", primary: "#8B5CF6" },
  { id: "parchment", name: "Parchment", bg: "#FAF6EE", primary: "#B45309" },
  { id: "forest", name: "Forest", bg: "#F2FBF7", primary: "#059669" },
  { id: "paper", name: "Paper", bg: "#FFFFFF", primary: "#111111" },
  { id: "mist", name: "Mist", bg: "#F1F4F8", primary: "#3B5B92" },
  { id: "sand", name: "Sand", bg: "#FBF5EE", primary: "#AE4128" },
  { id: "mint", name: "Mint", bg: "#F1FBF6", primary: "#0B6B4A" },
  { id: "galaxy", name: "Galaxy", bg: "#05060F", primary: "#818CF8" },
  { id: "graphite", name: "Graphite", bg: "#121212", primary: "#E5E5E5" },
  { id: "ocean", name: "Ocean", bg: "#0A1822", primary: "#38BDF8" },
  { id: "amber", name: "Amber", bg: "#140E08", primary: "#F59E0B" },
];
const VALID_THEMES = THEMES.map((t) => t.id);

function applyTheme(theme) {
  const chosen = VALID_THEMES.includes(theme) ? theme : "violet";
  if (chosen === "violet") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", chosen);
  }
  prefs.set("theme", chosen);
  syncThemeControls(chosen);
}

function setBionicMode(enabled) {
  state.bionicMode = Boolean(enabled);
  document.body.classList.toggle("bionic-mode", state.bionicMode);
  prefs.set("bionic", state.bionicMode);
  $("rs-bionic")?.setAttribute("aria-checked", state.bionicMode ? "true" : "false");
  if (state.currentCourse) renderChatMessages();
}

function setFocusMode(enabled) {
  state.focusMode = Boolean(enabled);
  document.body.classList.toggle("focus-mode", state.focusMode);
  prefs.set("focus", state.focusMode);
  $("rs-focus")?.setAttribute("aria-checked", state.focusMode ? "true" : "false");
}

// ---------- Reading settings panel ----------

const READ_FONTS = {
  dm: { href: null },
  inter: { href: "https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&display=swap" },
  atkinson: { href: "https://fonts.googleapis.com/css2?family=Atkinson+Hyperlegible:ital,wght@0,400;0,700;1,400;1,700&display=swap" },
  literata: { href: "https://fonts.googleapis.com/css2?family=Literata:ital,wght@0,400;0,500;0,600;0,700;1,400&display=swap" },
  "source-serif": { href: "https://fonts.googleapis.com/css2?family=Source+Serif+4:ital,wght@0,400;0,500;0,600;0,700;1,400&display=swap" },
  mono: { href: null }, // JetBrains Mono is already loaded in <head>
};
const READ_SIZE = { min: 1, max: 7, def: 4 };
const READ_MARGIN = { min: 1, max: 5, def: 4 };
const readPrefs = { font: "dm", size: READ_SIZE.def, margin: READ_MARGIN.def, bold: false };
const loadedFontLinks = new Set();

function clampStep(value, range) {
  const n = Math.round(Number(value));
  return Number.isFinite(n) && n >= range.min && n <= range.max ? n : range.def;
}

function syncThemeControls(theme) {
  document.querySelectorAll("#rs-swatches .rs-swatch").forEach((btn) => {
    btn.setAttribute("aria-pressed", btn.dataset.theme === theme ? "true" : "false");
  });
  const sel = $("rs-theme-select");
  if (sel) sel.value = theme;
}

function ensureReadFontLoaded(key) {
  const href = READ_FONTS[key]?.href;
  if (!href || loadedFontLinks.has(href)) return;
  loadedFontLinks.add(href);
  const link = document.createElement("link");
  link.rel = "stylesheet";
  link.href = href;
  document.head.appendChild(link);
}

function setReadAttr(name, value, isDefault) {
  const root = document.documentElement;
  if (isDefault) root.removeAttribute(name);
  else root.setAttribute(name, String(value));
}

function setReadFont(key) {
  readPrefs.font = Object.hasOwn(READ_FONTS, key) ? key : "dm";
  ensureReadFontLoaded(readPrefs.font);
  setReadAttr("data-rfont", readPrefs.font, readPrefs.font === "dm");
  prefs.set("read_font", readPrefs.font);
  const sel = $("rs-font-select");
  if (sel) sel.value = readPrefs.font;
}

function setReadSize(step) {
  readPrefs.size = clampStep(step, READ_SIZE);
  setReadAttr("data-rsize", readPrefs.size, readPrefs.size === READ_SIZE.def);
  prefs.set("read_size", readPrefs.size);
  const val = $("rs-size-val");
  if (val) val.textContent = `${readPrefs.size}/${READ_SIZE.max}`;
  const dec = $("rs-size-dec");
  const inc = $("rs-size-inc");
  if (dec) dec.disabled = readPrefs.size <= READ_SIZE.min;
  if (inc) inc.disabled = readPrefs.size >= READ_SIZE.max;
}

function setReadMargin(step) {
  readPrefs.margin = clampStep(step, READ_MARGIN);
  setReadAttr("data-rmargin", readPrefs.margin, readPrefs.margin === READ_MARGIN.def);
  prefs.set("read_margin", readPrefs.margin);
  const val = $("rs-margin-val");
  if (val) val.textContent = `${readPrefs.margin}/${READ_MARGIN.max}`;
  const dec = $("rs-margin-dec");
  const inc = $("rs-margin-inc");
  if (dec) dec.disabled = readPrefs.margin <= READ_MARGIN.min;
  if (inc) inc.disabled = readPrefs.margin >= READ_MARGIN.max;
}

function setReadBold(enabled) {
  readPrefs.bold = Boolean(enabled);
  setReadAttr("data-rbold", "1", !readPrefs.bold);
  prefs.set("read_bold", readPrefs.bold);
  $("rs-bold")?.setAttribute("aria-checked", readPrefs.bold ? "true" : "false");
}

function loadReadingPrefs() {
  setReadFont(prefs.get("read_font", "dm"));
  setReadSize(prefs.get("read_size", READ_SIZE.def));
  setReadMargin(prefs.get("read_margin", READ_MARGIN.def));
  setReadBold(prefs.get("read_bold", false) === true);
}

function readingPanelOpen() {
  return Boolean($("reading-panel")?.classList.contains("open"));
}

function openReadingPanel() {
  const panel = $("reading-panel");
  if (!panel) return;
  panel.classList.add("open");
  $("btn-reading-settings")?.setAttribute("aria-expanded", "true");
  panel.focus({ preventScroll: true });
}

function closeReadingPanel(restoreFocus = true) {
  const panel = $("reading-panel");
  if (!panel || !panel.classList.contains("open")) return;
  const hadFocus = panel.contains(document.activeElement);
  panel.classList.remove("open");
  const trigger = $("btn-reading-settings");
  trigger?.setAttribute("aria-expanded", "false");
  if (trigger && (restoreFocus || hadFocus)) trigger.focus();
}

function syncFullscreenSwitch() {
  $("rs-fullscreen")?.setAttribute("aria-checked", document.fullscreenElement ? "true" : "false");
}

async function toggleFullscreen() {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await document.documentElement.requestFullscreen();
  } catch (err) {
    showToast(`Full screen failed: ${err?.message || err}`, true);
  }
  syncFullscreenSwitch();
}

async function resetReadingSettings() {
  // Apply defaults to the UI without saving, then delete just the reading keys server-side.
  prefs.quietly(() => {
    applyTheme("violet");
    setReadFont("dm");
    setReadSize(READ_SIZE.def);
    setReadMargin(READ_MARGIN.def);
    setReadBold(false);
    setBionicMode(false);
    setFocusMode(false);
  });
  for (const k of ["theme", "read_font", "read_size", "read_margin", "read_bold", "bionic", "focus"]) prefs.set(k, null);
  if (document.fullscreenElement) {
    try {
      await document.exitFullscreen();
    } catch {
      /* ignore: already leaving fullscreen */
    }
  }
  syncFullscreenSwitch();
  showToast("Reading settings reset to defaults");
}

function initReadingPanel() {
  const panel = $("reading-panel");
  const trigger = $("btn-reading-settings");
  if (!panel || !trigger) return;

  const swatches = $("rs-swatches");
  const select = $("rs-theme-select");
  for (const t of THEMES) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "rs-swatch";
    btn.dataset.theme = t.id;
    btn.title = t.name;
    btn.setAttribute("aria-label", t.name);
    btn.setAttribute("aria-pressed", "false");
    btn.style.setProperty("--sw-bg", t.bg);
    btn.style.setProperty("--sw-dot", t.primary);
    btn.addEventListener("click", () => applyTheme(t.id));
    swatches.appendChild(btn);
    const opt = document.createElement("option");
    opt.value = t.id;
    opt.textContent = t.name;
    select.appendChild(opt);
  }
  select.addEventListener("change", () => applyTheme(select.value));
  syncThemeControls(prefs.get("theme", "violet"));

  $("rs-font-select").addEventListener("change", (e) => setReadFont(e.target.value));
  $("rs-size-dec").addEventListener("click", () => setReadSize(readPrefs.size - 1));
  $("rs-size-inc").addEventListener("click", () => setReadSize(readPrefs.size + 1));
  $("rs-margin-dec").addEventListener("click", () => setReadMargin(readPrefs.margin - 1));
  $("rs-margin-inc").addEventListener("click", () => setReadMargin(readPrefs.margin + 1));
  $("rs-bold").addEventListener("click", () => setReadBold(!readPrefs.bold));
  $("rs-bionic").addEventListener("click", () => {
    setBionicMode(!state.bionicMode);
    showToast(state.bionicMode ? "Bionic Reading enabled" : "Bionic Reading disabled");
  });
  $("rs-focus").addEventListener("click", () => {
    setFocusMode(!state.focusMode);
    showToast(state.focusMode ? "Focus Mode on (Esc to exit)" : "Focus Mode off");
  });

  if (document.fullscreenEnabled) {
    $("rs-fullscreen").addEventListener("click", toggleFullscreen);
    document.addEventListener("fullscreenchange", syncFullscreenSwitch);
    syncFullscreenSwitch();
  } else {
    $("rs-row-fullscreen").classList.add("hidden");
  }

  $("btn-reading-reset").addEventListener("click", resetReadingSettings);
  $("btn-reading-close").addEventListener("click", () => closeReadingPanel(true));
  trigger.addEventListener("click", () => (readingPanelOpen() ? closeReadingPanel(true) : openReadingPanel()));

  // Outside click closes (the trigger toggles itself, so it is excluded here).
  document.addEventListener("pointerdown", (e) => {
    if (!readingPanelOpen()) return;
    if (panel.contains(e.target) || trigger.contains(e.target)) return;
    closeReadingPanel(false);
  });
  // Capture phase + stopPropagation: Esc closes the panel before the Focus Mode handler can act.
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key === "Escape" && readingPanelOpen()) {
        e.preventDefault();
        e.stopPropagation();
        closeReadingPanel(true);
      }
    },
    true
  );
}

function applyInspectorPrefs() {
  const grid = document.querySelector(".studio-grid");
  if (!grid) return;
  const w = Number(prefs.get("inspector_width", 0));
  if (w >= 260 && w <= 620) grid.style.setProperty("--inspector-width", `${w}px`);
  grid.classList.toggle("inspector-minimized", prefs.get("inspector_min", false) === true);
}

function setSidebarCollapsed(collapsed) {
  const isCollapsed = Boolean(collapsed);
  document.body.classList.toggle("sidebar-collapsed", isCollapsed);
  prefs.set("sidebar_collapsed", isCollapsed);
}

// ---------- Data Loading ----------

async function loadProviders() {
  state.providers = await api("/api/providers");
  renderProviderStatus();
}

async function loadCatalog() {
  try {
    state.catalog = await api("/api/catalog");
  } catch {
    state.catalog = state.catalog || { catalogs: [], courses: [] };
  }
  renderSidebarCatalogs();
}

async function loadDashboard() {
  state.dashboard = await api("/api/dashboard");
  renderSidebarCourses();
  renderSidebarCatalogs();
  renderDashboard();
  loadActivity();
}

// ---------- Study Activity heatmap ----------

let activityReq = 0;
const MONTH_NAMES = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function parseLocalDate(iso) {
  const [y, m, d] = String(iso).split("-").map(Number);
  return new Date(y, (m || 1) - 1, d || 1);
}

function heatLevel(total) {
  if (total >= 10) return 4;
  if (total >= 6) return 3;
  if (total >= 3) return 2;
  if (total >= 1) return 1;
  return 0;
}

async function loadActivity() {
  const reqId = ++activityReq;
  try {
    const data = await api("/api/activity?days=371");
    if (reqId !== activityReq) return;
    renderActivity(data);
  } catch {
    if (reqId !== activityReq) return;
    $("activity-summary").textContent = "";
    $("activity-heatmap").innerHTML = `<p class="helper-text">Activity is unavailable right now.</p>`;
    $("activity-legend").classList.add("hidden");
  }
}

function renderActivity(data) {
  const days = Array.isArray(data?.days) ? data.days : [];
  const streak = Number(data?.streak) || 0;
  const active = Number(data?.active_days) || 0;
  $("activity-summary").textContent = `${streak}-day streak · ${active} active ${active === 1 ? "day" : "days"} in the last year`;
  $("activity-legend").classList.remove("hidden");
  if (!days.length) {
    $("activity-heatmap").innerHTML = `<p class="helper-text">No activity yet.</p>`;
    return;
  }

  const WEEKS = 53;
  const n = days.length;
  // Rows are Monday-first. The last date sits in the last column at its weekday row;
  // counting back from there keeps year boundaries and any weekday of "today" aligned.
  const lastRow = (parseLocalDate(days[n - 1].date).getDay() + 6) % 7;
  const cells = [];
  const monthStarts = [];
  let prevMonth = -1;
  for (let i = 0; i < n; i++) {
    const slot = 6 - lastRow + (n - 1 - i); // distance from the bottom-right slot
    const col = WEEKS - 1 - Math.floor(slot / 7);
    const row = 6 - (slot % 7);
    if (col < 0) continue;
    const d = days[i];
    const month = parseLocalDate(d.date).getMonth();
    if (month !== prevMonth) {
      monthStarts.push({ col, name: MONTH_NAMES[month] });
      prevMonth = month;
    }
    const total = Number(d.total) || 0;
    const label = `${d.date}: ${Number(d.focus_minutes) || 0} focus min, ${Number(d.habits) || 0} habits, ${Number(d.answers) || 0} answers`;
    cells.push(
      `<span class="heat-cell heat-l${heatLevel(total)}" role="img" style="grid-column:${col + 2};grid-row:${row + 2}" title="${escapeHtml(label)}" aria-label="${escapeHtml(label)}"></span>`
    );
  }
  // A short leading partial month would collide with the next label.
  if (monthStarts.length > 1 && monthStarts[1].col - monthStarts[0].col < 3) monthStarts.shift();
  const monthHtml = monthStarts
    .map((m) => `<span class="heat-month" style="grid-column:${m.col + 2} / span 3;grid-row:1" aria-hidden="true">${m.name}</span>`)
    .join("");
  const dayHtml = [["Mon", 2], ["Wed", 4], ["Fri", 6]]
    .map(([t, r]) => `<span class="heat-day" style="grid-column:1;grid-row:${r}" aria-hidden="true">${t}</span>`)
    .join("");
  $("activity-heatmap").innerHTML = `<div class="heatmap-grid">${monthHtml}${dayHtml}${cells.join("")}</div>`;
}

async function openCourse(slug) {
  const seq = ++state.openSeq;
  stashChatDraft();
  try {
    const course = await api(`/api/courses/${encodeURIComponent(slug)}`);
    if (seq !== state.openSeq) return; // a newer open won; do not paint this course over it
    state.currentCourse = course;
    state.viewedUnit.delete(slug);
    restoreChatDraft();
    state.mapDot = false;
    syncMapDot();
    expandCourses(ancestorSlugs(course));
    applyCourseDuration(course);
    showView("course");
    renderSidebarCourses();
    renderCourseStudio();
    closeMobileSidebar();
  } catch (err) {
    showToast(err.message, true);
  }
}

function showView(name) {
  $("view-dashboard").classList.toggle("hidden", name !== "dashboard");
  $("view-course").classList.toggle("hidden", name !== "course");
  $("nav-dashboard").classList.toggle("active", name === "dashboard");
  if (name === "dashboard") {
    if (state.focusMode) setFocusMode(false);
    stashChatDraft();
    state.openSeq += 1;
    state.currentCourse = null;
    $("header-context-title").textContent = "Dashboard";
    $("header-context-badge").classList.add("hidden");
    renderSidebarCourses();
    loadDashboard();
  }
}

function refreshInheritedRoleModels() {
  for (const role of ["learn", "plan"]) {
    const provSel = $(`set-${role}-provider`);
    if (provSel && !provSel.value) populateModelSelect($(`set-${role}-model`), "");
  }
}

function describeRole(role) {
  const r = state.providers?.roles?.[role];
  if (!r) return "";
  const names = { gemini: "Gemini", "claude-cli": "Claude CLI", "claude-api": "Claude API" };
  return `${names[r.provider] || r.provider} · ${r.model}`;
}

// ---------- Render: Provider Status ----------

function getProviderCurrentModel(provider) {
  const p = state.providers;
  if (!p) return "";
  if (provider === "gemini") return p.gemini.model;
  if (provider === "claude-cli") return p.claude_cli.model;
  if (provider === "claude-api") return p.claude_api.model;
  return "";
}

function populateModelSelect(selectEl, provider, selectedModel) {
  if (!selectEl || !state.providers) return;
  const list = state.providers.models?.[provider] || [];
  const current = selectedModel || getProviderCurrentModel(provider);
  const items = [...list];
  if (current && !items.some((m) => m.id === current)) {
    items.unshift({ id: current, label: current });
  }
  selectEl.disabled = !provider;
  if (!provider) {
    // Inherited: mirror whatever the Default row currently shows.
    const def = $("set-model-select");
    const defLabel = def?.selectedOptions?.[0]?.textContent || "default model";
    selectEl.innerHTML = `<option value="">${escapeHtml(defLabel)}</option>`;
    return;
  }
  selectEl.innerHTML = items
    .map((m) => `<option value="${escapeHtml(m.id)}">${escapeHtml(String(m.label).replace(/\s*\(Local CLI\)$/, ""))}</option>`)
    .join("");
  if (current) selectEl.value = current;
}

function renderProviderStatus() {
  const p = state.providers;
  if (!p) return;

  // Header pill shows the model that actually teaches (the "learn" task).
  const active = p.roles?.learn?.provider || p.active_provider;
  const learnModel = p.roles?.learn?.model || getProviderCurrentModel(active);
  const dot = $("provider-dot");
  const label = $("provider-label");

  let isOk = false;
  let text = "Configure AI";
  if (active === "gemini") {
    isOk = p.gemini.configured;
    text = isOk ? `Gemini · ${learnModel}` : "Gemini: Key Needed";
  } else if (active === "claude-cli") {
    isOk = p.claude_cli.configured;
    text = isOk ? `Claude CLI · ${learnModel}` : "Claude CLI Missing";
  } else if (active === "claude-api") {
    isOk = p.claude_api.configured;
    text = isOk ? `Claude API · ${learnModel}` : "Claude API: Key Needed";
  }

  dot.classList.toggle("ok", isOk);
  label.textContent = text;
  $("provider-status-pill").title = `Learning: ${describeRole("learn")}\nPlanning: ${describeRole("plan")}\nDefault: ${describeRole("default")}`;
}

function renderSettingsModal() {
  const p = state.providers;
  if (!p) return;
  $("set-provider").value = p.active_provider;
  populateModelSelect($("set-model-select"), p.active_provider);
  for (const role of ["learn", "plan"]) {
    const cfg = p.roles?.[role];
    const prov = cfg && !cfg.inherit ? cfg.provider : "";
    $(`set-${role}-provider`).value = prov;
    populateModelSelect($(`set-${role}-model`), prov, prov ? cfg.model : "");
  }
  $("set-gemini-key").value = "";
  $("set-anthropic-key").value = "";
  $("btn-clear-gemini-key")?.classList.toggle("hidden", p.gemini?.source !== "settings");
  $("btn-clear-anthropic-key")?.classList.toggle("hidden", p.claude_api?.source !== "settings");

  const cards = [
    {
      id: "gemini",
      title: "Gemini API",
      ok: p.gemini.configured,
      sub: p.gemini.configured ? `Connected (${p.gemini.source})` : "Not configured",
    },
    {
      id: "claude-cli",
      title: "Claude Local CLI",
      ok: p.claude_cli.configured,
      sub: p.claude_cli.configured ? "Ready (local login)" : "Not installed",
    },
    {
      id: "claude-api",
      title: "Claude API",
      ok: p.claude_api.configured,
      sub: p.claude_api.configured ? `Connected (${p.claude_api.source})` : "Optional key",
    },
  ];

  $("provider-cards").innerHTML = cards
    .map(
      (c) => `
      <div class="provider-card ${p.active_provider === c.id ? "active" : ""}">
        <div class="provider-card-title">${escapeHtml(c.title)}</div>
        <span class="badge ${c.ok ? "badge-success" : "badge-warn"}">${escapeHtml(c.sub)}</span>
      </div>`
    )
    .join("");
}

// ---------- Course tree helpers ----------

function loadCollapsedCourses() {
  const raw = prefs.get("collapsed_courses", []);
  return new Set(Array.isArray(raw) ? raw.filter((s) => typeof s === "string") : []);
}

function saveCollapsedCourses() {
  prefs.set("collapsed_courses", Array.from(state.collapsedCourses));
}

function expandCourses(slugs) {
  let changed = false;
  for (const s of slugs || []) {
    if (s && state.collapsedCourses.delete(s)) changed = true;
  }
  if (changed) saveCollapsedCourses();
}

function rollupOf(c) {
  const v = Number(c?.rollup ?? c?.overall ?? 0);
  return Number.isFinite(v) ? Math.max(0, Math.min(100, Math.round(v))) : 0;
}

// Builds a forest from the flat course list using parent_slug. A course whose parent is
// missing from the list is a root. Members of a parent cycle (bad data) are promoted to roots
// so every course is reachable exactly once and no traversal can loop.
function buildCourseTree(courses) {
  const bySlug = new Map();
  for (const c of courses || []) {
    if (c && c.slug && !bySlug.has(c.slug)) bySlug.set(c.slug, c);
  }
  const kids = new Map();
  const roots = [];
  for (const c of bySlug.values()) {
    const p = c.parent_slug;
    if (p && p !== c.slug && bySlug.has(p)) {
      if (!kids.has(p)) kids.set(p, []);
      kids.get(p).push(c);
    } else {
      roots.push(c);
    }
  }
  const seen = new Set();
  const mark = (start) => {
    const stack = [start];
    while (stack.length) {
      const n = stack.pop();
      if (seen.has(n.slug)) continue;
      seen.add(n.slug);
      for (const k of kids.get(n.slug) || []) stack.push(k);
    }
  };
  roots.forEach(mark);
  for (const c of bySlug.values()) {
    if (seen.has(c.slug)) continue;
    const siblings = kids.get(c.parent_slug);
    if (siblings) kids.set(c.parent_slug, siblings.filter((x) => x !== c));
    roots.push(c);
    mark(c);
  }
  return { bySlug, kids, roots };
}

// Depth-first walk over descendants of `root` (not including it). depth is 0 for direct children.
function walkSubtree(tree, root, fn) {
  const seen = new Set([root.slug]);
  const visit = (node, depth) => {
    for (const k of tree.kids.get(node.slug) || []) {
      if (seen.has(k.slug)) continue;
      seen.add(k.slug);
      fn(k, depth);
      visit(k, depth + 1);
    }
  };
  visit(root, 0);
}

function descendantSlugs(tree, slug) {
  const out = new Set();
  const root = tree.bySlug.get(slug);
  if (root) walkSubtree(tree, root, (n) => out.add(n.slug));
  return out;
}

function ancestorSlugs(course) {
  if (!course) return [];
  const path = (course.path || []).map((p) => p.slug).filter(Boolean);
  if (path.length) return path;
  const out = [];
  const bySlug = buildCourseTree(state.dashboard?.courses).bySlug;
  const seen = new Set([course.slug]);
  let p = course.parent_slug;
  while (p && !seen.has(p) && bySlug.has(p)) {
    seen.add(p);
    out.push(p);
    p = bySlug.get(p).parent_slug;
  }
  return out;
}

// Fills a <select> with "None" + every course as an indented tree.
function populateParentSelect(selectEl, { exclude = new Set(), selected = "" } = {}) {
  if (!selectEl) return;
  const tree = buildCourseTree(state.dashboard?.courses);
  selectEl.innerHTML = "";
  const none = document.createElement("option");
  none.value = "";
  none.textContent = "None (top-level course)";
  selectEl.appendChild(none);
  const add = (c, depth) => {
    if (exclude.has(c.slug)) return;
    const opt = document.createElement("option");
    opt.value = c.slug;
    opt.textContent = "   ".repeat(depth) + c.topic;
    selectEl.appendChild(opt);
  };
  for (const r of tree.roots) {
    if (exclude.has(r.slug)) continue;
    add(r, 0);
    const walk = (node, depth) => {
      for (const k of tree.kids.get(node.slug) || []) {
        if (exclude.has(k.slug)) continue;
        add(k, depth);
        walk(k, depth + 1);
      }
    };
    walk(r, 1);
  }
  selectEl.value = Array.from(selectEl.options).some((o) => o.value === selected) ? selected : "";
}

// ---------- Render: Sidebar & Dashboard ----------

const SB_ICONS = {
  more: `<svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.8"></circle><circle cx="12" cy="12" r="1.8"></circle><circle cx="19" cy="12" r="1.8"></circle></svg>`,
  chevron: `<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 6 15 12 9 18"></polyline></svg>`,
  add: `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><line x1="12" y1="5" x2="12" y2="19"></line><line x1="5" y1="12" x2="19" y2="12"></line></svg>`,
  check: `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 11l3 3L22 4"></path><path d="M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"></path></svg>`,
  settings: `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="4" y1="6" x2="20" y2="6"></line><line x1="4" y1="12" x2="20" y2="12"></line><line x1="4" y1="18" x2="20" y2="18"></line><circle cx="9" cy="6" r="2" fill="var(--color-card)"></circle><circle cx="15" cy="12" r="2" fill="var(--color-card)"></circle><circle cx="8" cy="18" r="2" fill="var(--color-card)"></circle></svg>`,
  edit: `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"></path><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"></path></svg>`,
  trash: `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path><path d="M10 11v6"></path><path d="M14 11v6"></path><path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"></path></svg>`,
};

function renderSidebarCourses() {
  closeSbMenu(false);
  const list = $("sidebar-courses");
  const scrollTop = list.scrollTop;
  const courses = state.dashboard?.courses || [];
  $("sidebar-course-count").textContent = String(courses.length);
  const activeSlug = state.currentCourse?.slug;

  if (!courses.length) {
    list.innerHTML = `<div class="sb-empty">No courses yet.</div>`;
    return;
  }

  const tree = buildCourseTree(courses);
  const seen = new Set();
  const renderNode = (c) => {
    if (seen.has(c.slug)) return "";
    seen.add(c.slug);
    const kids = tree.kids.get(c.slug) || [];
    const open = !state.collapsedCourses.has(c.slug);
    const pct = rollupOf(c);
    const name = escapeHtml(c.topic);
    const slug = escapeHtml(c.slug);
    const target = Number(c.target) || 80;
    const due = Number(c.due_count) || 0;
    const toggle = kids.length
      ? `<button class="sb-toggle ${open ? "open" : ""}" type="button" data-toggle-course="${slug}" aria-expanded="${open ? "true" : "false"}" aria-label="${open ? "Collapse" : "Expand"} ${name}">${SB_ICONS.chevron}</button>`
      : `<span class="sb-toggle-spacer" aria-hidden="true"></span>`;
    let meta;
    if (c.diag_progress) {
      meta = `<span class="sb-meta" title="Level check in progress">${Number(c.diag_progress.answered) || 0}/${Number(c.diag_progress.total) || 0}</span>`;
    } else if (c.needs_outline) {
      meta = `<span class="sb-meta sb-meta-new">New</span>`;
    } else {
      meta = `<span class="sb-meta ${pct >= target ? "sb-meta-hit" : ""}">${pct}%</span>`;
    }
    const dot = due > 0
      ? `<span class="sb-due" title="${due} review${due === 1 ? "" : "s"} due"><span class="sr-only">${due} review${due === 1 ? "" : "s"} due</span></span>`
      : "";
    const bar = c.needs_outline ? "" : `<span class="sb-bar" aria-hidden="true"><span style="width:${pct}%"></span></span>`;
    const childrenHtml = kids.length && open ? `<div class="sb-kids">${kids.map(renderNode).join("")}</div>` : "";
    return `
      <div class="sb-node">
        <div class="sb-row ${c.slug === activeSlug ? "active" : ""}">
          ${toggle}
          <button class="sb-item ${c.slug === activeSlug ? "active" : ""}" type="button" data-open-course="${slug}" title="${name}">
            <span class="sb-line">
              <span class="sb-title">${name}</span>
              <span class="sb-meta-slot">${dot}${meta}</span>
            </span>
            ${bar}
          </button>
          <button class="sb-more" type="button" data-more-course="${slug}" aria-label="More actions for ${name}" aria-haspopup="menu" aria-expanded="false">${SB_ICONS.more}</button>
        </div>
        ${childrenHtml}
      </div>`;
  };
  list.innerHTML = tree.roots.map(renderNode).join("");
  list.scrollTop = scrollTop;
}

// ---------- Sidebar catalogs ----------

const sbAdding = new Set();

function renderSidebarCatalogs() {
  const list = $("sidebar-catalogs");
  if (!list) return;
  const cat = state.catalog || { catalogs: [], courses: [] };
  $("sidebar-catalog-count").textContent = String(cat.catalogs.length);
  if (!cat.catalogs.length) {
    list.innerHTML = `<div class="sb-empty">No catalogs yet.</div>`;
    return;
  }
  if (!state.openCatalogs) {
    const first = cat.catalogs.find((c) => c.parent_id == null);
    state.openCatalogs = new Set(first ? [first.id] : []);
  }
  const bySlug = new Map((state.dashboard?.courses || []).map((c) => [String(c.topic || "").trim().toLowerCase(), c]));
  const kids = new Map();
  for (const c of cat.catalogs) {
    const k = c.parent_id ?? 0;
    if (!kids.has(k)) kids.set(k, []);
    kids.get(k).push(c);
  }
  const target = (h) => Number(h.target) || 80;
  const outline = (c) => {
    const have = bySlug.get(c.topic.trim().toLowerCase());
    const name = escapeHtml(c.topic);
    const active = have && have.slug === state.currentCourse?.slug;
    let meta = `<span class="sb-meta sb-meta-new">Add</span>`;
    let bar = "";
    if (have) {
      const pct = rollupOf(have);
      meta = have.needs_outline
        ? `<span class="sb-meta sb-meta-new">New</span>`
        : `<span class="sb-meta ${pct >= target(have) ? "sb-meta-hit" : ""}">${pct}%</span>`;
      bar = have.needs_outline ? "" : `<span class="sb-bar" aria-hidden="true"><span style="width:${pct}%"></span></span>`;
    }
    return `<div class="sb-node"><div class="sb-row ${active ? "active" : ""}">
      <span class="sb-toggle-spacer" aria-hidden="true"></span>
      <button class="sb-item ${active ? "active" : ""}" type="button" data-sbcat-add="${c.id}" title="${have ? "Open" : "Add to my courses"}: ${name}">
        <span class="sb-line"><span class="sb-title">${name}</span><span class="sb-meta-slot">${meta}</span></span>
        ${bar}
      </button></div></div>`;
  };
  // Average progress of the added courses anywhere inside a catalog.
  const stats = (id) => {
    let sum = 0, n = 0, total = 0;
    const walk = (cid) => {
      for (const x of cat.courses) {
        if (x.catalog_id !== cid) continue;
        total++;
        const h = bySlug.get(x.topic.trim().toLowerCase());
        if (h && !h.needs_outline) sum += rollupOf(h), n++;
      }
      for (const k of kids.get(cid) || []) walk(k.id);
    };
    walk(id);
    return { pct: n ? Math.round(sum / n) : null, total };
  };
  const folder = (c) => {
    const open = state.openCatalogs.has(c.id);
    const name = escapeHtml(c.name);
    const subs = kids.get(c.id) || [];
    const own = cat.courses.filter((x) => x.catalog_id === c.id);
    const st = stats(c.id);
    const word = `${st.total} course${st.total === 1 ? "" : "s"}`;
    const meta = `<span class="sb-meta" title="${word}">${st.total}${st.pct == null ? "" : ` \u00b7 ${st.pct}%`}</span>`;
    const bar = st.pct == null ? "" : `<span class="sb-bar" aria-hidden="true"><span style="width:${st.pct}%"></span></span>`;
    const empty = !subs.length && !own.length ? `<div class="sb-empty">No courses in this catalog</div>` : "";
    const inner = open ? `<div class="sb-kids">${subs.map(folder).join("")}${own.map(outline).join("")}${empty}</div>` : "";
    return `<div class="sb-node"><div class="sb-row sb-row-cat" draggable="true" data-sbcat-drag="${c.id}">
      <button class="sb-toggle ${open ? "open" : ""}" type="button" data-sbcat-toggle="${c.id}" aria-expanded="${open}" aria-label="${open ? "Collapse" : "Expand"} ${name}">${SB_ICONS.chevron}</button>
      <button class="sb-item" type="button" data-sbcat-toggle="${c.id}" title="${name} (Alt+Up/Down or drag to reorder)">
        <span class="sb-line"><span class="sb-title">${name}</span><span class="sb-meta-slot sb-meta-slot-wide">${meta}</span></span>
        ${bar}
      </button></div>${inner}</div>`;
  };
  list.innerHTML = (kids.get(0) || []).map(folder).join("");
}

// Reorder sibling catalogs. `beforeId` null = move to the end of the siblings.
async function reorderCatalog(id, beforeId) {
  const all = state.catalog.catalogs;
  const me = all.find((c) => c.id === id);
  if (!me || id === beforeId) return;
  const parent = me.parent_id ?? null;
  const sibs = all.filter((c) => (c.parent_id ?? null) === parent);
  const next = sibs.filter((c) => c.id !== id);
  const at = beforeId == null ? next.length : next.findIndex((c) => c.id === beforeId);
  if (at < 0) return;
  next.splice(at, 0, me);
  if (next.every((c, i) => c === sibs[i])) return;
  // Keep the flat list consistent: fill the siblings' slots in the new order.
  let k = 0;
  state.catalog.catalogs = all.map((c) => ((c.parent_id ?? null) === parent ? next[k++] : c));
  renderSidebarCatalogs();
  if (!$("modal-catalog").classList.contains("hidden")) renderCatalog();
  try {
    await api("/api/catalog/reorder", { method: "POST", body: JSON.stringify({ ids: next.map((c) => c.id) }) });
  } catch (err) {
    showToast(err.message, true);
    await loadCatalog();
  }
}

function clearCatalogDropMarks() {
  document.querySelectorAll(".sb-drop-before, .sb-drop-after, .sb-dragging").forEach((el) => el.classList.remove("sb-drop-before", "sb-drop-after", "sb-dragging"));
}

function setupCatalogReorder() {
  const root = $("sidebar-catalogs");
  let dragId = null;
  const siblingsOf = (id) => {
    const me = state.catalog.catalogs.find((c) => c.id === id);
    return state.catalog.catalogs.filter((c) => (c.parent_id ?? null) === (me?.parent_id ?? null));
  };
  root.addEventListener("dragstart", (e) => {
    const row = e.target.closest?.("[data-sbcat-drag]");
    if (!row) return;
    dragId = Number(row.dataset.sbcatDrag);
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", String(dragId));
    row.classList.add("sb-dragging");
  });
  root.addEventListener("dragover", (e) => {
    const row = e.target.closest?.("[data-sbcat-drag]");
    if (dragId == null || !row) return;
    const id = Number(row.dataset.sbcatDrag);
    if (id === dragId || !siblingsOf(dragId).some((c) => c.id === id)) return; // only among siblings
    e.preventDefault();
    const r = row.getBoundingClientRect();
    const after = e.clientY > r.top + r.height / 2;
    document.querySelectorAll(".sb-drop-before, .sb-drop-after").forEach((el) => el.classList.remove("sb-drop-before", "sb-drop-after"));
    row.classList.add(after ? "sb-drop-after" : "sb-drop-before");
  });
  root.addEventListener("drop", (e) => {
    const row = e.target.closest?.("[data-sbcat-drag]");
    if (dragId == null || !row) return;
    e.preventDefault();
    const id = Number(row.dataset.sbcatDrag);
    const after = row.classList.contains("sb-drop-after");
    const sibs = siblingsOf(dragId);
    const i = sibs.findIndex((c) => c.id === id);
    const beforeId = after ? (sibs[i + 1]?.id ?? null) : id;
    const moving = dragId;
    dragId = null;
    clearCatalogDropMarks();
    if (i >= 0) reorderCatalog(moving, beforeId === moving ? (sibs[i + 2]?.id ?? null) : beforeId);
  });
  root.addEventListener("dragend", () => {
    dragId = null;
    clearCatalogDropMarks();
  });
  // Keyboard: Alt+ArrowUp / Alt+ArrowDown on a focused catalog moves it one step.
  root.addEventListener("keydown", (e) => {
    if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
    const btn = e.target.closest?.("button.sb-item[data-sbcat-toggle]");
    if (!btn) return;
    e.preventDefault();
    const id = Number(btn.dataset.sbcatToggle);
    const sibs = siblingsOf(id);
    const i = sibs.findIndex((c) => c.id === id);
    const j = e.key === "ArrowUp" ? i - 1 : i + 1;
    if (j < 0 || j >= sibs.length) return;
    const beforeId = e.key === "ArrowUp" ? sibs[j].id : (sibs[j + 1]?.id ?? null);
    reorderCatalog(id, beforeId).then(() => root.querySelector(`button.sb-item[data-sbcat-toggle="${id}"]`)?.focus());
  });
}

// ---------- Sidebar course menu (single shared popover) ----------

const sbMenu = { el: null, btn: null };

function closeSbMenu(returnFocus = false) {
  const { el, btn } = sbMenu;
  if (!el) return;
  el.remove();
  sbMenu.el = null;
  sbMenu.btn = null;
  if (btn && btn.isConnected) {
    btn.setAttribute("aria-expanded", "false");
    btn.closest(".sb-row")?.classList.remove("menu-open");
    if (returnFocus) btn.focus();
  }
}

function openSbMenu(btn, focusFirst) {
  closeSbMenu(false);
  const slug = btn.dataset.moreCourse;
  const c = (state.dashboard?.courses || []).find((x) => x.slug === slug);
  if (!c) return;
  const items = [{ action: "add", icon: SB_ICONS.add, label: "Add sub-course" }];
  if (!c.is_container) {
    const label = c.needs_outline
      ? (c.diag_progress ? "Continue level check" : "Check my level")
      : (c.diag_progress ? "Continue placement check" : "Placement check");
    items.push({ action: "check", icon: SB_ICONS.check, label });
  }
  items.push({ action: "edit", icon: SB_ICONS.edit, label: "Edit course" });
  items.push({ action: "settings", icon: SB_ICONS.settings, label: "Course settings" });
  const menu = document.createElement("div");
  menu.className = "sb-menu";
  menu.setAttribute("role", "menu");
  menu.setAttribute("aria-label", `Actions for ${c.topic}`);
  menu.dataset.slug = slug;
  const itemHtml = (it, cls = "") =>
    `<button class="sb-menu-item ${cls}" type="button" role="menuitem" tabindex="-1" data-menu-action="${it.action}">${it.icon}<span>${escapeHtml(it.label)}</span></button>`;
  menu.innerHTML =
    items.map((it) => itemHtml(it)).join("") +
    `<div class="sb-menu-sep" role="separator"></div>` +
    itemHtml({ action: "delete", icon: SB_ICONS.trash, label: "Delete course" }, "danger");
  document.body.appendChild(menu);

  const r = btn.getBoundingClientRect();
  const mw = menu.offsetWidth;
  const mh = menu.offsetHeight;
  const gap = 4;
  let top = r.bottom + gap;
  if (top + mh > window.innerHeight - 8) top = Math.max(8, r.top - gap - mh);
  let left = r.right - mw;
  left = Math.max(8, Math.min(left, window.innerWidth - mw - 8));
  menu.style.top = `${top}px`;
  menu.style.left = `${left}px`;

  sbMenu.el = menu;
  sbMenu.btn = btn;
  btn.setAttribute("aria-expanded", "true");
  btn.closest(".sb-row")?.classList.add("menu-open");
  if (focusFirst) menu.querySelector("[role=menuitem]")?.focus();
}

async function runSbMenuAction(action, slug) {
  closeSbMenu(false);
  if (action === "add") {
    closeMobileSidebar();
    openCreateModal(slug);
    return;
  }
  if (action === "check") {
    if (state.currentCourse?.slug !== slug) await openCourse(slug);
    const cur = state.currentCourse;
    if (cur?.slug === slug) openDiagnostic(slug, cur.topic);
    return;
  }
  if (action === "edit") {
    if (state.currentCourse?.slug !== slug) await openCourse(slug);
    if (state.currentCourse?.slug === slug) openCourseEditModal();
    return;
  }
  await openCourse(slug);
  if (state.currentCourse?.slug !== slug) return;
  if (action === "settings") openSettingsModal("course");
  else if (action === "delete") $("btn-delete-course")?.click();
}

function bindSidebarMenu() {
  document.addEventListener("click", (e) => {
    const moreBtn = e.target.closest("[data-more-course]");
    if (moreBtn) {
      e.stopPropagation();
      if (sbMenu.btn === moreBtn) closeSbMenu(false);
      else openSbMenu(moreBtn, e.detail === 0);
      return;
    }
    const item = e.target.closest(".sb-menu-item");
    if (item && sbMenu.el) {
      runSbMenuAction(item.dataset.menuAction, sbMenu.el.dataset.slug);
      return;
    }
    if (sbMenu.el && !e.target.closest(".sb-menu")) closeSbMenu(false);
  });
  document.addEventListener("keydown", (e) => {
    const moreBtn = e.target.closest?.("[data-more-course]");
    if (moreBtn && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
      e.preventDefault();
      openSbMenu(moreBtn, true);
      return;
    }
    if (!sbMenu.el) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeSbMenu(true);
      return;
    }
    if (!e.target.closest(".sb-menu")) return;
    const items = Array.from(sbMenu.el.querySelectorAll("[role=menuitem]"));
    const i = items.indexOf(document.activeElement);
    let next = null;
    if (e.key === "ArrowDown") next = items[(i + 1) % items.length];
    else if (e.key === "ArrowUp") next = items[(i - 1 + items.length) % items.length];
    else if (e.key === "Home") next = items[0];
    else if (e.key === "End") next = items[items.length - 1];
    else if (e.key === "Tab") {
      closeSbMenu(true);
      return;
    }
    if (next) {
      e.preventDefault();
      next.focus();
    }
  }, true);
  $("sidebar").addEventListener("scroll", () => closeSbMenu(false), true);
  window.addEventListener("resize", () => closeSbMenu(false));
}

function renderResume(courses) {
  const el = $("resume-block");
  if (!el) return;
  const all = [];
  const seen = new Set();
  const walk = (list) => {
    for (const c of list || []) {
      if (!c || !c.slug || seen.has(c.slug)) continue;
      seen.add(c.slug);
      all.push(c);
      if (Array.isArray(c.children)) walk(c.children.filter((k) => k && typeof k === "object"));
    }
  };
  walk(courses);
  const items = [];
  for (const c of all) {
    if (c.diag_progress) {
      const total = Number(c.diag_progress.total) || 0;
      const answered = Math.min(Number(c.diag_progress.answered) || 0, total);
      items.push({ c, attr: "data-check-level", label: `${c.needs_outline ? "Level check" : "Placement check"} · ${answered} of ${total} answered` });
    } else if (c.pending_question) {
      items.push({ c, attr: "data-open-course", label: "Question waiting" });
    } else if (Number(c.due_count) > 0) {
      items.push({ c, attr: "data-open-course", label: `${c.due_count} review${c.due_count === 1 ? "" : "s"} due` });
    }
  }
  const ts = (c) => {
    const t = c.last_message_at ? Date.parse(c.last_message_at) : NaN;
    return Number.isFinite(t) ? t : -Infinity;
  };
  items.sort((a, b) => ts(b.c) - ts(a.c));
  const top = items.slice(0, 3);
  el.classList.toggle("hidden", !top.length);
  el.innerHTML = top.length
    ? `<h2 class="resume-title" id="resume-title">Continue where you left off</h2>
       <div class="resume-list">${top
         .map(
           ({ c, attr, label }) => `
         <button class="resume-item" type="button" ${attr}="${escapeHtml(c.slug)}">
           <span class="resume-text">
             <span class="resume-course">${escapeHtml(c.topic)}</span>
             <span class="resume-reason">${escapeHtml(label)}</span>
           </span>
           <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 6 15 12 9 18"></polyline></svg>
         </button>`
         )
         .join("")}</div>`
    : "";
}

function renderDashboard() {
  const d = state.dashboard;
  if (!d) return;
  const { stats, courses } = d;

  // KPI Ring
  const circumference = 2 * Math.PI * 26;
  const pct = Math.max(0, Math.min(100, stats.overall_mastery || 0));
  $("kpi-ring-fill").style.strokeDashoffset = String(circumference * (1 - pct / 100));
  $("kpi-overall").textContent = `${pct}%`;
  $("kpi-mastered-sub").textContent = `${stats.mastered_courses} of ${stats.active_courses} at target`;
  $("kpi-courses").textContent = String(stats.active_courses);
  $("kpi-due").textContent = String(stats.reviews_due);
  $("kpi-gaps").textContent = String(stats.open_gaps);

  renderPomodoroStats(d.pomodoro);
  renderHabits(d.habits || []);
  renderResume(courses);

  // Courses grid: root courses only (sub-courses nest inside cards)
  if (!courses.length) {
    $("courses-grid").innerHTML = `
      <div class="empty-state">
        <h3>Start Your Mastery Journey</h3>
        <p>Add a specific course or set a broad goal and let AI generate a multi-course curriculum for you.</p>
        <div class="empty-actions">
          <button class="btn btn-primary" type="button" id="btn-empty-onboard">Adaptive Setup</button>
          <button class="btn btn-secondary" type="button" id="btn-empty-new">Create Your First Course</button>
        </div>
      </div>`;
    $("btn-empty-onboard")?.addEventListener("click", openOnboardingModal);
    $("btn-empty-new")?.addEventListener("click", () => openCreateModal());
    return;
  }

  const tree = buildCourseTree(courses);

  const renderCourseCard = (c, idx, tree) => {
    const kids = tree.kids.get(c.slug) || [];
    const isContainer = Boolean(c.is_container);
    const hasKids = kids.length > 0;
    const bigPct = hasKids ? rollupOf(c) : c.overall;
    const noOutline = Boolean(c.needs_outline) && !isContainer;
    const flat = [];
    walkSubtree(tree, c, (n, depth) => flat.push({ n, depth }));
    const MAX_SUB = 8;
    const subRows = flat
      .slice(0, MAX_SUB)
      .map(({ n, depth }) => {
        const p = rollupOf(n);
        return `
          <button class="subcourse-row" type="button" style="--d:${Math.min(depth, 6)}" data-open-course="${escapeHtml(n.slug)}" title="${escapeHtml(n.topic)}">
            <span class="subcourse-name">${escapeHtml(n.topic)}</span>
            <span class="module-mini-bar" aria-hidden="true"><span style="width:${p}%"></span></span>
            <span class="module-mini-score">${p}%</span>
          </button>`;
      })
      .join("");
    const subHtml = flat.length
      ? `<div class="subcourse-list">
           <div class="subcourse-title">Sub-courses</div>
           ${subRows}
           ${flat.length > MAX_SUB ? `<div class="subcourse-more">+${flat.length - MAX_SUB} more</div>` : ""}
         </div>`
      : "";

    const noOutlineHtml = `
          <div class="course-noutline">
            <p>No outline yet. A short level check builds it for your level.</p>
            <button class="btn btn-secondary btn-sm" type="button" data-check-level="${escapeHtml(c.slug)}">${c.diag_progress ? "Continue level check" : "Check my level"}</button>
            ${c.diag_progress ? `<span class="dg-progress-hint">${escapeHtml(dgProgressText(c.diag_progress))}</span>` : ""}
          </div>`;
    const modsHtml = isContainer || noOutline
      ? ""
      : (c.modules || [])
          .slice(0, 4)
          .map((m) => {
            const sc = m.score ?? 0;
            const lbl = m.score === null ? "?" : `${m.score}%`;
            return `
          <div class="module-mini-row">
            <span class="module-mini-name">${m.no}. ${escapeHtml(m.name)}</span>
            <div class="module-mini-bar"><span style="width:${sc}%"></span></div>
            <span class="module-mini-score">${lbl}</span>
          </div>`;
          })
          .join("");

    return `
      <article class="course-card" style="--stagger:${idx};" data-open-course="${escapeHtml(c.slug)}" tabindex="0" role="button" aria-label="Open course ${escapeHtml(c.topic)}">
        <div class="course-card-head">
          <div>
            <div class="course-badges">
              ${hasKids ? `<span class="badge badge-violet">${flat.length} sub-course${flat.length === 1 ? "" : "s"}</span>` : ""}
              ${noOutline ? `<span class="badge badge-muted">No outline</span>` : ""}
              ${c.due_count ? `<span class="badge badge-cyan">${c.due_count} due</span>` : ""}
              ${c.open_gap_count ? `<span class="badge badge-danger">${c.open_gap_count} gap${c.open_gap_count > 1 ? "s" : ""}</span>` : ""}
            </div>
            <h3 class="course-card-title">${escapeHtml(c.topic)}</h3>
            ${c.goal ? `<p class="course-card-goal">${escapeHtml(c.goal)}</p>` : ""}
          </div>
          <div class="course-big-pct">${noOutline ? "&ndash;" : `${bigPct}%`}</div>
        </div>

        <div class="progress-wrap">
          <div class="progress-track">
            <div class="progress-fill" style="width:${bigPct}%"></div>
            ${isContainer ? "" : `<div class="target-marker" style="left:${c.target}%" title="Target: ${c.target}%"></div>`}
          </div>
          ${
            isContainer
              ? `<div class="progress-meta"><span>Progress across sub-courses</span></div>`
              : `<div class="progress-meta">
            <span>Level ${c.level} &middot; ${escapeHtml(c.level_label)}</span>
            <span>Target ${c.target}%</span>
          </div>`
          }
        </div>

        ${noOutline ? noOutlineHtml : ""}
        ${modsHtml ? `<div class="module-mini-list">${modsHtml}</div>` : ""}
        ${subHtml}

        <div class="course-card-footer">
          <span class="section-hint">${isContainer ? "Groups sub-courses" : noOutline ? "No units yet" : `${c.total_units} unit${c.total_units === 1 ? "" : "s"} &middot; ${(c.terms || []).length} terms`}</span>
          <span class="badge badge-violet">Continue &rarr;</span>
        </div>
      </article>`;
  };

  $("courses-grid").innerHTML = `<div class="courses-grid">${tree.roots.map((c, i) => renderCourseCard(c, i, tree)).join("")}</div>`;
}

// ---------- Render: Course Studio ----------

function focusUnitLabel(c) {
  if (!c.focus_unit) return "Not set";
  for (const m of c.modules || []) {
    const u = (m.units || []).find((x) => x.unit_code === c.focus_unit);
    if (u) return `${u.unit_code} ${u.name}`;
  }
  return c.focus_unit;
}

function renderCourseStudio() {
  const c = state.currentCourse;
  if (!c) return;

  $("course-title").textContent = c.topic;
  const headPct = (c.children || []).length ? rollupOf(c) : c.overall;
  const pctLabel = c.needs_outline ? "No outline" : `${headPct}%`;
  $("course-pct-badge").textContent = pctLabel;
  renderBreadcrumb(c);
  $("header-context-title").textContent = c.topic;
  $("header-context-badge").textContent = pctLabel;
  $("header-context-badge").classList.remove("hidden");
  $("course-level-badge").textContent = `L${c.level} ${c.level_label}`;
  $("course-level-badge").classList.toggle("hidden", Boolean(c.is_container));
  const subCount = (c.children || []).length;
  $("course-meta").textContent = c.is_container
    ? `${subCount} sub-course${subCount === 1 ? "" : "s"} · progress is the average of everything inside`
    : `Target ${c.target}% · Focus: ${focusUnitLabel(c)}${c.goal ? " · " + c.goal : ""}`;
  $("course-tone-select").value = c.tone || "balanced";
  $("btn-diagnostic").classList.toggle("hidden", Boolean(c.is_container) || !(c.needs_outline || (c.modules || []).length));
  const dp = c.diag_progress;
  const baseLabel = c.needs_outline ? "Level check" : "Placement check";
  $("btn-diagnostic-label").textContent = dp ? `Continue ${baseLabel.toLowerCase()}` : baseLabel;
  const dpHint = $("diagnostic-progress");
  dpHint.textContent = dp ? dgProgressText(dp) : "";
  dpHint.classList.toggle("hidden", !dp);

  renderChatMessages();
  syncChatLock();
  renderSkillMap();
  renderGaps();
  renderTerms();
}

function renderBreadcrumb(c) {
  const el = $("course-breadcrumb");
  if (!el) return;
  const path = c.path || [];
  if (!path.length) {
    el.classList.add("hidden");
    el.innerHTML = "";
    return;
  }
  const chevron = `<svg class="breadcrumb-sep" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 6 15 12 9 18"></polyline></svg>`;
  el.innerHTML = path
    .map((p) => `<button class="breadcrumb-link" type="button" data-open-course="${escapeHtml(p.slug)}" title="${escapeHtml(p.topic)}">${escapeHtml(p.topic)}</button>`)
    .join(chevron);
  el.classList.remove("hidden");
}

const UNDO_SVG = `<svg class="ico-undo" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="1 4 1 10 7 10"></polyline><path d="M3.51 15a9 9 0 1 0 2.13-9.36L1 10"></path></svg>`;

// ---------- Chat threads (one per unit) ----------

function findUnitById(c, id) {
  if (id == null) return null;
  for (const m of c.modules || []) {
    const u = (m.units || []).find((x) => x.id === id);
    if (u) return u;
  }
  return null;
}

// Thread key of a message: its unit id, or null when it has no live unit.
function msgThread(m) {
  return m.unit_code == null ? null : (m.unit_id ?? null);
}

function chatViewMode(c) {
  return state.chatView.get(c.slug) === "all" ? "all" : "unit";
}

// The unit whose thread is on screen. Follows the focus unless an automatic advance pinned the old one.
function viewedUnitId(c) {
  const focus = c.focus_unit_id ?? null;
  if (state.viewedUnit.has(c.slug)) {
    const v = state.viewedUnit.get(c.slug);
    if (v !== focus && findUnitById(c, v)) return v;
    state.viewedUnit.delete(c.slug);
  }
  return focus;
}

// Viewing an older, mastered unit after an automatic advance: the input would send to the new focus unit.
function chatAdvanced(c) {
  return Boolean(c) && chatViewMode(c) === "unit" && viewedUnitId(c) !== (c.focus_unit_id ?? null);
}

function chatDraftKey(c) {
  const id = chatViewMode(c) === "all" ? (c.focus_unit_id ?? null) : viewedUnitId(c);
  return `${c.slug}:${id ?? ""}`;
}

function unitLabel(u) {
  return u ? `${u.unit_code} · ${u.name}` : "";
}

const BUBBLE_SVG = `<svg class="ico-bubble" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path></svg>`;
const TRASH_SVG = `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path><path d="M10 11v6"></path><path d="M14 11v6"></path><path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"></path></svg>`;

const EDIT_SVG = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"></path><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"></path></svg>`;

function parseMeta(m) {
  try {
    return JSON.parse(m?.meta_json || "{}") || {};
  } catch {
    return {};
  }
}

// For each message the learner sent: may it be sent again with new text? That replaces the tutor's reply
// and takes its grade back, so it is offered only for the last message of the thread on screen, and only
// when that grade is the newest one. Anything else can still have its text corrected in place.
function editInfo(c, allMsgs) {
  const info = new Map();
  const lastUser = new Map();
  allMsgs.forEach((m, i) => {
    if (m.role === "user") lastUser.set(msgThread(m), i);
  });
  allMsgs.forEach((m, i) => {
    if (m.role !== "user" || m.id == null) return;
    const t = msgThread(m);
    let canResend = lastUser.get(t) === i && t !== null;
    if (canResend) {
      const reply = allMsgs.slice(i + 1).find((x) => msgThread(x) === t);
      if (reply && reply.role !== "assistant") canResend = false;
      const meta = parseMeta(reply);
      const graded = Boolean(meta.score) && !meta.score.undone;
      if (graded && reply.id !== c.last_grade_message_id) canResend = false;
      // The new answer goes to the focus unit; a grade that moved the focus on is taken back with it.
      if (t !== (c.focus_unit_id ?? null) && !(graded && advanceOf(meta))) canResend = false;
    }
    info.set(m.id, { canResend });
  });
  return info;
}

function userBubbleHtml(c, m, info, locked) {
  const ed = state.editMsg;
  if (ed && ed.slug === c.slug && ed.id === m.id) {
    const note = ed.canResend
      ? "Sending it again replaces the tutor's reply and takes back its grade."
      : "Saves the text only. The tutor's reply and the grades stay as they are.";
    return `<div class="msg msg-user msg-editing">
      <label class="sr-only" for="msg-edit-input">Edit your message</label>
      <textarea id="msg-edit-input" class="msg-edit-input" rows="3" maxlength="20000"${ed.busy ? " disabled" : ""}>${escapeHtml(ed.text)}</textarea>
      <div class="msg-edit-note">${note}</div>
      <div class="msg-edit-actions">
        <button class="btn btn-ghost btn-sm" type="button" data-edit-cancel${ed.busy ? " disabled" : ""}>Cancel</button>
        <button class="btn btn-secondary btn-sm" type="button" data-edit-save${ed.busy ? " disabled aria-busy=\"true\"" : ""}>${ed.busy ? "Working…" : ed.canResend ? "Send again" : "Save"}</button>
      </div>
    </div>`;
  }
  const edited = Boolean(parseMeta(m).edited_at);
  const tools =
    !locked && m.id != null && info.has(m.id)
      ? `<div class="msg-tools"><button class="msg-edit-btn" type="button" data-edit-msg="${m.id}" aria-label="Edit this message">${EDIT_SVG}<span>Edit</span></button></div>`
      : "";
  return `<div class="msg msg-user">${escapeHtml(m.content).replace(/\n/g, "<br/>")}${edited ? `<span class="msg-edited"> (edited)</span>` : ""}${tools}</div>`;
}

function threadMessages(c) {
  const msgs = c.messages || [];
  if (chatViewMode(c) === "all") return msgs;
  const v = viewedUnitId(c);
  return msgs.filter((m) => msgThread(m) === v);
}

function renderThreadHead(c) {
  const el = $("chat-thread-head");
  if (!el) return;
  if (c.is_container || c.needs_outline || !(c.modules || []).length) {
    el.classList.add("hidden");
    el.innerHTML = "";
    return;
  }
  const mode = chatViewMode(c);
  const v = viewedUnitId(c);
  const u = findUnitById(c, v);
  const count = threadMessages(c).length;
  const title =
    mode === "all"
      ? `<span class="thread-name">All messages</span>`
      : u
        ? `<span class="thread-name" title="${escapeHtml(unitLabel(u))}">${escapeHtml(unitLabel(u))}</span><span class="thread-score">${u.score}%</span>`
        : `<span class="thread-name">Earlier messages</span>`;
  const tab = (id, label) =>
    `<button class="thread-tab${mode === id ? " active" : ""}" type="button" role="tab" id="chat-tab-${id}" data-chat-view="${id}" aria-selected="${mode === id}" aria-controls="chat-messages" tabindex="${mode === id ? 0 : -1}">${label}</button>`;
  const clearLabel = mode === "all" ? "Clear all messages" : "Clear this thread";
  el.classList.remove("hidden");
  el.innerHTML = `
    <div class="thread-title">${title}</div>
    <div class="thread-controls">
      <div class="thread-seg" role="tablist" aria-label="Chat view">${tab("unit", "This unit")}${tab("all", "All")}</div>
      <button class="btn btn-ghost btn-sm thread-clear" type="button" data-clear-thread="${mode}"${count ? "" : " disabled"}>${TRASH_SVG}<span>${clearLabel}</span></button>
    </div>`;
}

function goButtonHtml(c) {
  const u = findUnitById(c, c.focus_unit_id);
  const code = u ? u.unit_code : c.focus_unit || "";
  return `<button class="btn btn-primary btn-sm thread-go" type="button" data-focus-unit="${escapeHtml(code)}">Go to ${escapeHtml(u ? unitLabel(u) : code)}</button>`;
}

function renderChatHint(c) {
  const el = $("chat-hint");
  if (!el) return;
  let html = "";
  const pend = state.chatPending.get(c.slug);
  if (c.needs_outline || c.is_container) html = "";
  else if (pend) html = `<span>Waiting for the tutor's reply in ${escapeHtml(pend.unitCode || "this course")}</span>`;
  else if (chatAdvanced(c)) {
    const u = findUnitById(c, c.focus_unit_id);
    html = `<span>This unit is mastered — go to ${escapeHtml(u ? u.unit_code : c.focus_unit || "the next unit")} to continue</span>${goButtonHtml(c)}`;
  } else if (chatViewMode(c) === "all" && c.focus_unit) html = `<span>Sending to ${escapeHtml(c.focus_unit)}</span>`;
  el.innerHTML = html;
  el.classList.toggle("hidden", !html);
}

// Draft-safe change of the visible thread: park the text, change, bring back the text of the new thread.
function switchChatThread(change) {
  const c = state.currentCourse;
  if (!c) return;
  stashChatDraft();
  change(c);
  restoreChatDraft(c.slug);
  renderChatMessages();
  syncChatLock();
}

function setChatView(mode, { focus = false } = {}) {
  const c = state.currentCourse;
  if (!c) return;
  switchChatThread(() => {
    if (mode === "all") state.chatView.set(c.slug, "all");
    else state.chatView.delete(c.slug);
  });
  if (focus) $(`chat-tab-${mode === "all" ? "all" : "unit"}`)?.focus();
}

function renderChatMessages() {
  const c = state.currentCourse;
  const container = $("chat-messages");
  const allMsgs = c.messages || [];
  renderThreadHead(c);
  renderChatHint(c);
  const msgs = threadMessages(c);
  const mode = chatViewMode(c);
  const viewed = viewedUnitId(c);
  const pend = state.chatPending.get(c.slug);
  const pendingHere = Boolean(pend) && (mode === "all" || (pend.unitId ?? null) === viewed);

  if (!allMsgs.length && c.is_container) {
    container.innerHTML = `
      <div class="msg msg-assistant">
        <div class="msg-meta"><span>Teacher Aristotle</span><span>Ready</span></div>
        <div class="msg-body">
          <h2>${escapeHtml(c.topic)}</h2>
          <p>This course groups <strong>${(c.children || []).length}</strong> sub-courses. Pick one in the <strong>Skill Map</strong> to start learning, or ask here about the roadmap as a whole.</p>
        </div>
      </div>`;
    return;
  }

  if (!allMsgs.length && c.needs_outline) {
    container.innerHTML = `
      <div class="msg msg-assistant">
        <div class="msg-meta"><span>Teacher Aristotle</span><span>Ready</span></div>
        <div class="msg-body">
          <h2>${escapeHtml(c.topic)}</h2>
          <p>This course has no outline yet. A short level check lets me build it for your level, or I can build a beginner course right away.</p>
        </div>
        ${outlineActionsHtml(c, "msg-actions")}
      </div>`;
    return;
  }

  const viewedUnit = findUnitById(c, viewed);
  if (!msgs.length && !pendingHere) {
    if (viewedUnit) {
      const elsewhere = allMsgs.length > 0 && mode === "unit";
      container.innerHTML = `
      <div class="msg msg-assistant">
        <div class="msg-meta"><span>Teacher Aristotle</span><span>Ready</span></div>
        <div class="msg-body">
          <h2>Start unit ${escapeHtml(viewedUnit.unit_code)} — ${escapeHtml(viewedUnit.name)}</h2>
          <p>This unit has no conversation yet. Click <strong>Continue Unit</strong> below or type your first message to begin.</p>
          ${elsewhere ? `<button class="btn btn-ghost btn-sm thread-showall" type="button" data-chat-view="all">Show all messages</button>` : ""}
        </div>
      </div>`;
      container.scrollTop = container.scrollHeight;
      return;
    }
    container.innerHTML = `
      <div class="msg msg-assistant">
        <div class="msg-meta"><span>Teacher Aristotle</span><span>Ready</span></div>
        <div class="msg-body">
          <h2>Welcome to ${escapeHtml(c.topic)}</h2>
          <p>Current mastery is <strong>${(c.children || []).length ? rollupOf(c) : c.overall}%</strong> (target ${c.target}%). Focus unit: <code>${escapeHtml(c.focus_unit || "Module 1")}</code>.</p>
          <p>Click <strong>Continue Unit</strong> below or type your first message to begin. Tutor model: <strong>${escapeHtml(describeRole("learn") || "not configured")}</strong>.</p>
          ${allMsgs.length && mode === "unit" ? `<button class="btn btn-ghost btn-sm thread-showall" type="button" data-chat-view="all">Show all messages</button>` : ""}
        </div>
      </div>`;
    return;
  }

  const extra = state.sysLines.get(c.slug) || [];
  const editable = editInfo(c, allMsgs);
  const editLocked = state.chatPending.has(c.slug) || state.undoBusy.has(c.slug);
  let prevThread = c.focus_unit_id ?? null;
  container.innerHTML = msgs
    .map((m) => {
      let divider = "";
      if (mode === "all") {
        const t = msgThread(m);
        if (t !== prevThread) {
          const du = findUnitById(c, t);
          divider = `<div class="thread-divider" role="separator"><span>${escapeHtml(du ? unitLabel(du) : "Earlier messages")}</span></div>`;
        }
        prevThread = t;
      }
      const tail = extra
        .filter((l) => m.id != null && l.afterId === m.id)
        .map((l) => systemLineHtml(l.text))
        .join("");
      if (m.role === "user") {
        return `${divider}${userBubbleHtml(c, m, editable, editLocked)}${tail}`;
      }
      let metaObj = {};
      try {
        metaObj = JSON.parse(m.meta_json || "{}");
      } catch {}
      const sc = metaObj.score;
      const undone = Boolean(sc?.undone);
      const canUndo = Boolean(sc) && !undone && m.id != null && m.id === c.last_grade_message_id && !state.chatPending.has(c.slug);
      const undoBusy = state.undoBusy.has(c.slug);
      const scoreBadge = sc
        ? `<div class="score-row"><div class="score-pill ${undone ? "undone" : sc.delta < 0 ? "neg" : ""}"${undone ? ` title="This grade was taken back"` : ""}>
             <span class="score-text">${escapeHtml(sc.unit)}: ${sc.before}% &rarr; ${sc.after}%${sc.notes?.length ? ` (${escapeHtml(sc.notes.join("; "))})` : ""}</span>${undone ? `<span class="score-undone-label">Grade undone</span>` : ""}
           </div>${canUndo ? `<button class="btn btn-ghost btn-sm btn-undo" type="button" data-undo-grade="${m.id}" aria-label="Undo this grade for unit ${escapeHtml(sc.unit)}"${undoBusy ? " disabled" : ""}>${UNDO_SVG}<span>Undo</span></button>` : ""}</div>`
        : "";
      const provLabel = m.provider ? `${m.provider}${m.model ? " · " + m.model : ""}` : "Teacher Aristotle";
      return `${divider}
        <div class="msg msg-assistant">
          <div class="msg-meta"><span>Teacher Aristotle</span><span>${escapeHtml(provLabel)}</span></div>
          <div class="msg-body">${renderMarkdown(m.content)}</div>
          ${scoreBadge}
        </div>${undone ? "" : advanceLines(advanceOf(metaObj)).map(systemLineHtml).join("")}${tail}`;
    })
    .join("");

  if (pendingHere) {
    container.innerHTML += `
      <div class="msg msg-user">${escapeHtml(pend.text).replace(/\n/g, "<br/>")}</div>
      <div class="typing-indicator" aria-label="Tutor is thinking">
        <span class="typing-dot"></span>
        <span class="typing-dot"></span>
        <span class="typing-dot"></span>
      </div>`;
  }
  if (chatAdvanced(c)) container.innerHTML += `<div class="thread-advance">${goButtonHtml(c)}</div>`;
  const editor = state.editMsg && state.editMsg.slug === c.slug ? container.querySelector(".msg-edit-input") : null;
  if (editor) {
    editor.style.height = "auto";
    editor.style.height = `${Math.min(editor.scrollHeight + 2, 320)}px`;
    if (state.editMsg.focusPending && !state.editMsg.busy) {
      state.editMsg.focusPending = false;
      editor.focus();
      editor.setSelectionRange(editor.value.length, editor.value.length);
      editor.closest(".msg-editing")?.scrollIntoView({ block: "nearest" });
    }
  } else {
    container.scrollTop = container.scrollHeight;
  }
}

// "Check my level" + "Build without a check" buttons; keeps the busy state across re-renders.
function outlineActionsHtml(c, cls) {
  const slug = escapeHtml(c.slug);
  const busy = state.outlineBusy.has(c.slug);
  return `<div class="${cls}">
    <button class="btn btn-primary btn-sm" type="button" data-check-level="${slug}"${busy ? " disabled" : ""}>${c.diag_progress ? "Continue level check" : "Check my level"}</button>
    <button class="btn btn-secondary btn-sm" type="button" data-build-outline="${slug}"${busy ? ` disabled aria-busy="true"` : ""}>${busy ? "Building your course…" : "Build without a check"}</button>
    ${c.diag_progress ? `<span class="dg-progress-hint">${escapeHtml(dgProgressText(c.diag_progress))}</span>` : ""}
  </div>`;
}

// Chat input and quick prompts stay off until the course has an outline.
function syncChatLock() {
  const locked = Boolean(state.currentCourse?.needs_outline);
  $("chat-input").disabled = locked || chatAdvanced(state.currentCourse);
  $("chat-locked-hint").classList.toggle("hidden", !locked);
  if (state.currentCourse) renderChatHint(state.currentCourse);
  setChatBusy(chatBusyHere());
}

function renderSkillMap() {
  const c = state.currentCourse;
  const el = $("tab-map");
  const children = c.children || [];
  let subHtml = "";
  if (children.length) {
    subHtml = `
      <div class="subcourse-block">
        <div class="subcourse-block-head">
          <span class="subcourse-title">Sub-courses</span>
          <button class="btn btn-secondary btn-sm" type="button" data-add-child="${escapeHtml(c.slug)}">Add sub-course</button>
        </div>
        ${children
          .map((k) => {
            const p = rollupOf(k);
            return `
          <button class="subcourse-row" type="button" style="--d:0" data-open-course="${escapeHtml(k.slug)}" title="${escapeHtml(k.topic)}">
            <span class="subcourse-name">${escapeHtml(k.topic)}</span>
            ${k.child_count ? `<span class="badge badge-muted">${k.child_count} sub</span>` : ""}
            <span class="module-mini-bar" aria-hidden="true"><span style="width:${p}%"></span></span>
            <span class="module-mini-score">${p}%</span>
          </button>`;
          })
          .join("")}
      </div>`;
  }
  if (c.needs_outline && !children.length && !c.is_container) {
    el.innerHTML = `
      <div class="outline-empty">
        <h3>This course has no outline yet.</h3>
        <p>Check your level and the outline is built for it, or build a beginner course right away.</p>
        ${outlineActionsHtml(c, "outline-empty-actions")}
      </div>`;
    return;
  }
  if (!c.modules?.length) {
    el.innerHTML =
      subHtml +
      `<p class="helper-text">${children.length || c.is_container ? "This course groups its sub-courses. Open one to start learning." : "No modules in this course yet."}</p>`;
    return;
  }

  el.innerHTML = subHtml + c.modules
    .map((m) => {
      const mScore = m.score === null ? "Not tested" : `${m.score}%`;
      const splitting = state.splitBusy.has(`${c.slug}:${m.no}`);
      const unitsHtml = m.units.length
        ? m.units
            .map((u) => {
              const isFocus = u.unit_code === c.focus_unit;
              const tags = [];
              const mastered = unitIsMastered(c, u);
              if (mastered) tags.push(`<span class="badge badge-success">Mastered</span>`);
              if (isFocus) tags.push(`<span class="badge badge-violet">Current</span>`);
              if (u.open_gaps) tags.push(`<span class="badge badge-danger">${u.open_gaps} gap</span>`);
              if (u.held) tags.push(`<span class="badge badge-warn">${escapeHtml(u.held)}</span>`);
              if (u.due_date) tags.push(`<span class="badge ${u.is_due ? "badge-cyan" : "badge-muted"}">due ${escapeHtml(u.due_date.slice(5))}</span>`);
              if (u.message_count > 0) tags.push(`<span class="unit-msgs" role="img" aria-label="${u.message_count} message${u.message_count === 1 ? "" : "s"}">${BUBBLE_SVG}<span aria-hidden="true">${u.message_count}</span></span>`);
              return `
                <button class="unit-row ${isFocus ? "focus" : ""} ${mastered ? "mastered" : ""}" type="button" data-focus-unit="${escapeHtml(u.unit_code)}">
                  <div class="unit-info">
                    <span class="unit-name">${mastered ? CHECK_SVG : ""}${escapeHtml(u.unit_code)} ${escapeHtml(u.name)}</span>
                    ${tags.length ? `<div class="unit-tags">${tags.join("")}</div>` : ""}
                  </div>
                  <span class="unit-score">${u.score}%</span>
                </button>`;
            })
            .join("")
        : `${
            splitting
              ? `<div class="split-busy" role="status"><span class="ob-spinner" aria-hidden="true"></span><span>Building units for ${escapeHtml(m.name)}…</span></div>`
              : ""
          }<button class="btn btn-secondary btn-sm btn-full" type="button" data-split-module="${m.no}"${splitting ? ` disabled aria-busy="true"` : ""}>Split Module into Units</button>`;
      const modDone = moduleIsDone(c, m);

      return `
        <div class="mod-block ${modDone ? "done" : ""}">
          <div class="mod-head">
            <span class="mod-title">${m.no}. ${escapeHtml(m.name)}</span>
            ${modDone ? `<span class="badge badge-success">${CHECK_SVG}Complete</span>` : ""}
            <span class="badge badge-muted">${mScore}</span>
          </div>
          ${unitsHtml}
        </div>`;
    })
    .join("");
  applyMapFlash();
}

function renderGaps() {
  const c = state.currentCourse;
  const el = $("gaps-list");
  if (!c.gaps?.length) {
    el.innerHTML = `<p class="helper-text">No knowledge gaps recorded yet. Wrong or partial answers automatically open a gap until you answer right twice in a row.</p>`;
    return;
  }
  el.innerHTML = c.gaps
    .map(
      (g) => `
      <div class="gap-item ${g.status === "closed" ? "closed" : ""}">
        <div style="display:flex;justify-content:space-between;margin-bottom:4px;font-weight:700;">
          <span>Unit ${escapeHtml(g.unit_code)}</span>
          <span class="badge ${g.status === "closed" ? "badge-success" : "badge-danger"}">
            ${g.status === "closed" ? "Closed" : `Open (${g.hits}/2)`}
          </span>
        </div>
        <div>${escapeHtml(g.text)}</div>
      </div>`
    )
    .join("");
}

function updateExportButton() {
  const c = state.currentCourse;
  const btn = $("btn-export-anki");
  if (!c || !btn) return;
  const openGaps = (c.gaps || []).filter((g) => g.status !== "closed").length;
  const empty = !(c.terms?.length || openGaps);
  btn.disabled = empty;
  $("export-anki-hint").textContent = empty
    ? "Nothing to export yet. Add terms or collect gaps first."
    : "Terms and open gaps. Anki: File → Import, comma-separated.";
}

async function downloadAnkiCsv() {
  const c = state.currentCourse;
  if (!c) return;
  const btn = $("btn-export-anki");
  btn.disabled = true;
  try {
    // Fetch first so a failure shows a message instead of a silent no-op or a broken tab.
    const res = await fetch(`/api/courses/${encodeURIComponent(c.slug)}/export.csv`);
    if (!res.ok) {
      const data = await res.json().catch(() => ({}));
      throw new Error(data.error || `Export failed (${res.status})`);
    }
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${c.slug}-anki.csv`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 2000);
    const cards = (c.terms || []).length + (c.gaps || []).filter((g) => g.status === "open").length;
    showToast(`Exported ${cards} card${cards === 1 ? "" : "s"} to ${c.slug}-anki.csv (Downloads)`);
  } catch (err) {
    showToast(err.message, true);
  } finally {
    updateExportButton();
  }
}

function renderTerms() {
  const c = state.currentCourse;
  const el = $("terms-list");
  updateExportButton();
  if (!c.terms?.length) {
    el.innerHTML = `<p class="helper-text">No saved terms yet. Add key concepts above or let Teacher Aristotle record them as you learn.</p>`;
    return;
  }
  el.innerHTML = c.terms
    .map(
      (t) => `
      <div class="term-card">
        <div class="term-word">${escapeHtml(t.term)}</div>
        <div class="term-def">${escapeHtml(t.meaning)}</div>
      </div>`
    )
    .join("");
}

// ---------- Pomodoro & Habit Tracker ----------

function renderPomodoroStats(stats) {
  if (!stats) return;
  $("pomo-today-stats").textContent = `${stats.today_count} pomodoro${stats.today_count === 1 ? "" : "s"} · ${stats.today_minutes} min focused today`;
}

const POMO_PRESETS = { 15: "sprint", 25: "focus", 90: "deep" };

function pomoIsPaused() {
  return !state.pomoRunning && state.pomoSeconds > 0 && state.pomoSeconds < state.pomoDurationMin * 60;
}

function updatePomodoroDisplay() {
  const total = state.pomoDurationMin * 60;
  const circ = 2 * Math.PI * 52;
  const ratio = total > 0 ? state.pomoSeconds / total : 0;
  const clock = formatClock(state.pomoSeconds);
  const labels = { sprint: "Quick Sprint", focus: "Pomodoro", deep: "Deep Work" };
  const running = state.pomoRunning;
  const mid = pomoIsPaused();

  // Dashboard card
  const disp = $("pomo-display");
  if (disp) disp.textContent = clock;
  const ring = $("pomo-ring-fill");
  if (ring) ring.style.strokeDashoffset = String(circ * (1 - ratio));
  const sub = $("pomo-mode-label");
  if (sub) sub.textContent = labels[state.pomoMode] || "Focus";
  const tbtn = $("btn-pomo-toggle");
  if (tbtn) tbtn.textContent = running ? "Pause" : mid ? "Resume" : "Start Focus";

  // Studio pill
  const pill = $("btn-studio-pomo");
  if (pill) {
    pill.classList.toggle("active", running);
    pill.setAttribute("aria-pressed", running ? "true" : "false");
    pill.setAttribute(
      "aria-label",
      running
        ? `Pause focus timer, ${clock} left`
        : mid
          ? `Resume focus timer, ${clock} left`
          : `Start ${state.pomoDurationMin} minute focus timer`
    );
  }
  const ptime = $("studio-pomo-time");
  if (ptime) ptime.textContent = clock;
  const bar = $("studio-pomo-bar");
  if (bar) bar.style.transform = `scaleX(${running || mid ? Math.max(0, Math.min(1, 1 - ratio)) : 0})`;
  const rbtn = $("btn-studio-pomo-reset");
  if (rbtn) rbtn.classList.toggle("hidden", !mid && !(state.pomoSeconds <= 0));

  // Document title
  if (!state.pomoBaseTitle) state.pomoBaseTitle = document.title;
  document.title = running ? `${clock} · ${state.pomoBaseTitle}` : state.pomoBaseTitle;
}

function setPomodoroMode(mode, minutes) {
  clearInterval(state.pomoInterval);
  state.pomoRunning = false;
  state.pomoMode = mode;
  state.pomoDurationMin = minutes;
  state.pomoSeconds = minutes * 60;
  state.pomoWarned = false;
  document.querySelectorAll("[data-pomo-mode]").forEach((b) => {
    b.classList.toggle("active", b.dataset.pomoMode === mode && Number(b.dataset.pomoMin) === minutes);
  });
  updatePomodoroDisplay();
}

function applyCourseDuration(course) {
  if (state.pomoRunning || pomoIsPaused()) return;
  const min = Number(course?.minutes) || 0;
  if (!min) return;
  if (POMO_PRESETS[min]) setPomodoroMode(POMO_PRESETS[min], min);
  else setPomodoroMode("focus", min);
}

async function completePomodoroSession() {
  const slug = state.pomoCourseSlug || "";
  try {
    const res = await api("/api/pomodoro/complete", {
      method: "POST",
      body: JSON.stringify({
        mode: state.pomoMode,
        duration_minutes: state.pomoDurationMin,
        course_slug: slug,
      }),
    });
    renderPomodoroStats(res.pomodoro);
    loadActivity();
    showToast(`Session complete! +${state.pomoDurationMin} min logged to SQLite`);
  } catch (err) {
    showToast(err.message, true);
  }
}

function tickPomodoro() {
  if (!state.pomoRunning) return;
  const remaining = Math.max(0, Math.ceil((state.pomoEndAt - Date.now()) / 1000));
  state.pomoSeconds = remaining;
  if (remaining === 0) {
    clearInterval(state.pomoInterval);
    state.pomoRunning = false;
    updatePomodoroDisplay();
    completePomodoroSession();
    return;
  }
  if (!state.pomoWarned && remaining <= 300 && state.pomoDurationMin > 10) {
    state.pomoWarned = true;
    showToast("5 minutes left in your session!");
  }
  updatePomodoroDisplay();
}

function togglePomodoro() {
  if (state.pomoRunning) {
    tickPomodoro();
    if (!state.pomoRunning) return; // finished just now
    clearInterval(state.pomoInterval);
    state.pomoRunning = false;
    updatePomodoroDisplay();
  } else {
    if (state.pomoSeconds <= 0) state.pomoSeconds = state.pomoDurationMin * 60;
    if (!pomoIsPaused()) state.pomoCourseSlug = state.currentCourse?.slug || "";
    state.pomoRunning = true;
    state.pomoEndAt = Date.now() + state.pomoSeconds * 1000;
    // Already inside the last 5 minutes (resume): do not warn again.
    state.pomoWarned = state.pomoSeconds <= 300;
    clearInterval(state.pomoInterval);
    state.pomoInterval = setInterval(tickPomodoro, 500);
    updatePomodoroDisplay();
  }
}

function resetPomodoro() {
  setPomodoroMode(state.pomoMode, state.pomoDurationMin);
}

function renderHabits(habits) {
  const doneCount = habits.filter((h) => h.completed_today).length;
  $("habit-summary").textContent = `${doneCount} of ${habits.length} completed today`;
  const container = $("habits-list");
  if (!habits.length) {
    container.innerHTML = `<p class="helper-text">No habits yet. Add a daily study habit above to build consistency.</p>`;
    return;
  }

  container.innerHTML = habits
    .map((h) => {
      const dots = (h.last_7_days || [])
        .map((d) => `<span class="habit-dot ${d.done ? "done" : ""}" title="${escapeHtml(d.date)}">${escapeHtml(d.label)}</span>`)
        .join("");
      return `
        <div class="habit-row ${h.completed_today ? "done" : ""}">
          <div class="habit-left">
            <button class="habit-check" type="button" data-toggle-habit="${h.id}" aria-label="Toggle ${escapeHtml(h.title)}" aria-pressed="${h.completed_today ? "true" : "false"}">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <polyline points="20 6 9 17 4 12"></polyline>
              </svg>
            </button>
            <span class="habit-title">${escapeHtml(h.title)}</span>
          </div>
          <div class="habit-right">
            <span class="badge ${h.streak > 0 ? "badge-violet" : "badge-muted"}">${h.streak}d</span>
            <div class="habit-dots">${dots}</div>
            <button class="habit-del-btn" type="button" data-delete-habit="${h.id}" title="Delete habit" aria-label="Delete habit">
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </div>
        </div>`;
    })
    .join("");
}

// ---------- Clock ----------

function formatClock(sec) {
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

// ---------- Chat & Actions ----------

function chatBusyHere() {
  const slug = state.currentCourse?.slug;
  return Boolean(slug && state.chatPending.has(slug));
}

// The chat box keeps a separate unsent text per thread (course + unit).
function stashChatDraft() {
  const c = state.currentCourse;
  const input = $("chat-input");
  if (!c || !input) return;
  const key = chatDraftKey(c);
  if (input.value) state.chatDrafts.set(key, input.value);
  else state.chatDrafts.delete(key);
}

function restoreChatDraft() {
  const c = state.currentCourse;
  const input = $("chat-input");
  if (input) input.value = c ? state.chatDrafts.get(chatDraftKey(c)) || "" : "";
}

function setChatBusy(busy) {
  const off = busy || Boolean(state.currentCourse?.needs_outline) || chatAdvanced(state.currentCourse);
  $("btn-send-chat").disabled = off;
  document.querySelectorAll(".quick-prompts .chip").forEach((chip) => {
    chip.disabled = off;
  });
}

async function sendChatMessage(text) {
  const c = state.currentCourse;
  if (!c || state.chatPending.has(c.slug) || c.needs_outline || chatAdvanced(c)) return false;
  const trimmed = text.trim();
  if (!trimmed) return false;

  const slug = c.slug;
  const sentUnitId = c.focus_unit_id ?? null;
  const draftKey = `${slug}:${sentUnitId ?? ""}`;
  state.chatPending.set(slug, { text: trimmed, unitId: sentUnitId, unitCode: c.focus_unit || "" });
  renderChatMessages();
  syncChatLock();

  try {
    // Server picks the provider/model configured for the "learn" task.
    const res = await api(`/api/courses/${encodeURIComponent(slug)}/chat`, {
      method: "POST",
      body: JSON.stringify({ message: trimmed }),
    });
    state.chatPending.delete(slug);
    const adv = res.applied?.advance || null;
    if (adv) noteAdvance(slug, adv);
    if (state.currentCourse?.slug === slug) {
      // Stay on the answered thread when the reply moved the focus on; the user decides when to follow.
      const watching = viewedUnitId(state.currentCourse) === sentUnitId;
      state.currentCourse = res.course;
      if (watching && (res.course.focus_unit_id ?? null) !== sentUnitId && findUnitById(res.course, sentUnitId)) {
        state.viewedUnit.set(slug, sentUnitId);
      }
      if (adv) ensureAdvanceLine(res.course, adv);
      renderCourseStudio();
    }
    loadDashboard().catch(() => {});
    if (adv) announceAdvance(slug, res.course?.topic || c.topic, adv);
    return true;
  } catch (err) {
    state.chatPending.delete(slug);
    if (state.currentCourse?.slug === slug) {
      renderChatMessages();
      if (!$("chat-input").value && chatDraftKey(state.currentCourse) === draftKey) $("chat-input").value = trimmed;
      else if (!state.chatDrafts.has(draftKey)) state.chatDrafts.set(draftKey, trimmed);
    } else if (!state.chatDrafts.has(draftKey)) {
      // The user moved to another course: give the text back to its own thread, not this one.
      state.chatDrafts.set(draftKey, trimmed);
    }
    showToast(`${c.topic}: ${err.message}`, true);
    return false;
  } finally {
    state.chatPending.delete(slug);
    if (state.currentCourse) syncChatLock();
  }
}

// Sets the focus unit; the chat switches to that unit's thread at once. Errors are the only toast.
async function focusUnit(unitCode) {
  const slug = state.currentCourse?.slug;
  if (!slug) return;
  try {
    const updated = await api(`/api/courses/${encodeURIComponent(slug)}/focus`, {
      method: "POST",
      body: JSON.stringify({ unit_code: unitCode }),
    });
    if (state.currentCourse?.slug !== slug) return;
    stashChatDraft();
    state.currentCourse = updated;
    state.viewedUnit.delete(slug);
    restoreChatDraft();
    renderCourseStudio();
  } catch (err) {
    showToast(err.message, true);
  }
}

async function clearChatThread(mode) {
  const c = state.currentCourse;
  if (!c) return;
  const slug = c.slug;
  let body = null;
  let question = "Clear all messages in this course? This cannot be undone.";
  let done = "All messages cleared";
  if (mode !== "all") {
    const v = viewedUnitId(c);
    const u = findUnitById(c, v);
    if (u) {
      body = { unit_id: u.id };
      question = `Clear the conversation for unit ${u.unit_code}? This cannot be undone.`;
      done = `Thread ${u.unit_code} cleared`;
    } else {
      body = { orphans: true };
      question = "Clear the earlier messages that belong to no unit? This cannot be undone.";
      done = "Earlier messages cleared";
    }
  }
  if (!confirm(question)) return;
  try {
    await api(`/api/courses/${encodeURIComponent(slug)}/chat`, {
      method: "DELETE",
      ...(body ? { body: JSON.stringify(body) } : {}),
    });
    if (!body) state.sysLines.delete(slug);
    const fresh = await api(`/api/courses/${encodeURIComponent(slug)}`);
    if (state.currentCourse?.slug === slug) {
      state.currentCourse = fresh;
      renderCourseStudio();
    }
    loadDashboard().catch(() => {});
    showToast(done);
  } catch (err) {
    showToast(err.message, true);
  }
}

function openMessageEditor(id) {
  const c = state.currentCourse;
  const m = (c?.messages || []).find((x) => x.id === id && x.role === "user");
  if (!c || !m || state.chatPending.has(c.slug)) return;
  const info = editInfo(c, c.messages || []).get(id);
  if (!info) return;
  state.editMsg = { slug: c.slug, id, text: m.content, canResend: info.canResend, busy: false, focusPending: true };
  renderChatMessages();
}

function closeMessageEditor() {
  if (state.editMsg?.busy) return;
  state.editMsg = null;
  if (state.currentCourse) renderChatMessages();
}

async function saveEditedMessage() {
  const ed = state.editMsg;
  const c = state.currentCourse;
  if (!ed || !c || c.slug !== ed.slug || ed.busy) return;
  const text = ed.text.trim();
  const slug = ed.slug;
  const original = (c.messages || []).find((x) => x.id === ed.id);
  if (!text) {
    showToast("Message cannot be empty", true);
    return;
  }
  if (original && original.content.trim() === text) {
    closeMessageEditor();
    return;
  }
  ed.busy = true;
  renderChatMessages();
  const refresh = async () => {
    try {
      const fresh = await api(`/api/courses/${encodeURIComponent(slug)}`);
      if (state.currentCourse?.slug === slug) {
        state.currentCourse = fresh;
        renderCourseStudio();
      }
    } catch {}
  };
  try {
    if (!ed.canResend) {
      const res = await api(`/api/courses/${encodeURIComponent(slug)}/messages/${ed.id}`, {
        method: "PATCH",
        body: JSON.stringify({ content: text }),
      });
      state.editMsg = null;
      if (state.currentCourse?.slug === slug) {
        state.currentCourse = res.course;
        renderChatMessages();
      }
      showToast("Message updated");
      return;
    }
    const res = await api(`/api/courses/${encodeURIComponent(slug)}/messages/${ed.id}/rewind`, { method: "POST" });
    const rw = res.rewound || {};
    state.editMsg = null;
    const gone = new Set(rw.removed || []);
    state.sysLines.set(slug, (state.sysLines.get(slug) || []).filter((l) => !gone.has(l.afterId)));
    const unit = findUnitById(res.course, rw.unit_id);
    if (rw.undone && unit) {
      state.masteredUnits.delete(`${slug}:${unit.unit_code}`);
      state.doneModules.delete(`${slug}:${unit.unit_code.split(".")[0]}`);
    }
    if (state.currentCourse?.slug === slug) {
      state.currentCourse = res.course;
      renderCourseStudio();
      if ((res.course.focus_unit_id ?? null) !== (rw.unit_id ?? null) && unit) await focusUnit(unit.unit_code);
    }
    loadDashboard().catch(() => {});
    // On a failed send the text goes back to the chat box, so nothing typed is lost.
    await sendChatMessage(text);
  } catch (err) {
    if (state.editMsg) state.editMsg.busy = false;
    showToast(err.message, true);
    if (err.status === 404 || err.status === 409) {
      state.editMsg = null;
      await refresh();
    } else if (state.currentCourse?.slug === slug) {
      renderChatMessages();
    }
  }
}

async function undoGrade(messageId) {
  const cur = state.currentCourse;
  if (!cur || !messageId || state.undoBusy.has(cur.slug) || state.chatPending.has(cur.slug)) return;
  const slug = cur.slug;
  state.undoBusy.add(slug);
  renderChatMessages();
  try {
    const res = await api(`/api/courses/${encodeURIComponent(slug)}/undo-grade`, {
      method: "POST",
      body: JSON.stringify({ message_id: messageId }),
    });
    state.undoBusy.delete(slug);
    const u = res.undone || {};
    const unit = String(u.unit || "");
    state.sysLines.set(slug, (state.sysLines.get(slug) || []).filter((l) => l.afterId !== messageId));
    if (unit) {
      state.masteredUnits.delete(`${slug}:${unit}`);
      state.doneModules.delete(`${slug}:${unit.split(".")[0]}`);
    }
    if (state.currentCourse?.slug === slug) {
      state.currentCourse = res.course;
      renderCourseStudio();
    }
    loadDashboard().catch(() => {});
    showToast(`Grade undone — unit ${unit} back to ${u.score_after_undo}%`);
  } catch (err) {
    state.undoBusy.delete(slug);
    showToast(err.message, true);
    if (err.status === 404 || err.status === 409) {
      try {
        const fresh = await api(`/api/courses/${encodeURIComponent(slug)}`);
        if (state.currentCourse?.slug === slug) {
          state.currentCourse = fresh;
          renderCourseStudio();
        }
      } catch {}
    } else if (state.currentCourse?.slug === slug) {
      renderChatMessages();
    }
  } finally {
    state.undoBusy.delete(slug);
  }
}

// ---------- Stage switching (advance) ----------

const CHECK_SVG = `<svg class="ico-check" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 6 9 17 4 12"></polyline></svg>`;

function unitIsMastered(c, u) {
  return state.masteredUnits.has(`${c.slug}:${u.unit_code}`) || (Number(u.score) >= Number(c.target) && Number(c.target) > 0);
}

function moduleIsDone(c, m) {
  if (state.doneModules.has(`${c.slug}:${m.no}`)) return true;
  return (m.units || []).length > 0 && m.units.every((u) => unitIsMastered(c, u));
}

function advanceOf(meta) {
  return meta?.applied?.advance || meta?.advance || null;
}

function advanceLines(adv) {
  if (!adv) return [];
  if (adv.course_done) return ["Course complete — every unit reached your target"];
  const dest = adv.to ? ` — now on ${adv.to}${adv.to_name ? ` · ${adv.to_name}` : ""}` : "";
  if (adv.module_done) return [`Module ${adv.module_no} complete${dest}`];
  return [`Unit ${adv.from} mastered${dest}`];
}

function systemLineHtml(text) {
  return `<div class="msg-system">${CHECK_SVG}<span>${escapeHtml(text)}</span></div>`;
}

// Fallback when the saved message meta does not carry the advance yet.
function ensureAdvanceLine(course, adv) {
  const msgs = course.messages || [];
  const last = msgs[msgs.length - 1];
  let saved = null;
  try {
    saved = advanceOf(JSON.parse(last?.meta_json || "{}"));
  } catch {}
  if (saved || !last) return;
  const list = state.sysLines.get(course.slug) || [];
  if (last.id == null) return;
  for (const text of advanceLines(adv)) list.push({ afterId: last.id, text });
  state.sysLines.set(course.slug, list);
}

function addSystemLine(slug, text) {
  if (state.currentCourse?.slug !== slug) return;
  const list = state.sysLines.get(slug) || [];
  const lastMsg = (state.currentCourse.messages || []).at(-1);
  if (lastMsg?.id == null) return;
  list.push({ afterId: lastMsg.id, text });
  state.sysLines.set(slug, list);
}

function syncMapDot() {
  const tab = document.querySelector('.inspector-panel .tab[data-tab="map"]');
  if (!tab) return;
  tab.classList.toggle("has-dot", state.mapDot);
  if (state.mapDot) tab.setAttribute("aria-label", "Skill Map, updated");
  else tab.removeAttribute("aria-label");
}

function markMapDot(slug) {
  if (state.currentCourse?.slug !== slug) return;
  if ($("tab-map").classList.contains("active")) return;
  state.mapDot = true;
  syncMapDot();
}

// Scrolls inside the skill map panel only (never the page) and plays a one-time highlight.
function applyMapFlash() {
  const f = state.mapFlash;
  const c = state.currentCourse;
  const panel = $("tab-map");
  if (!f || !c || f.slug !== c.slug || !panel.classList.contains("active")) return;
  state.mapFlash = null;
  const row = [...panel.querySelectorAll("[data-focus-unit]")].find((b) => b.dataset.focusUnit === f.unit);
  if (!row) return;
  const pr = panel.getBoundingClientRect();
  const rr = row.getBoundingClientRect();
  const top = panel.scrollTop + (rr.top - pr.top) - (pr.height - rr.height) / 2;
  const reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  panel.scrollTo({ top: Math.max(0, top), behavior: reduce ? "auto" : "smooth" });
  row.classList.add("unit-flash");
  row.addEventListener("animationend", () => row.classList.remove("unit-flash"), { once: true });
}

// Before the re-render: remember what to mark.
function noteAdvance(slug, adv) {
  if (adv.from) state.masteredUnits.add(`${slug}:${adv.from}`);
  if (adv.module_done && adv.module_no) state.doneModules.add(`${slug}:${adv.module_no}`);
  if (adv.to) state.mapFlash = { slug, unit: adv.to };
}

// After the re-render: dot, toast, automatic module split.
function announceAdvance(slug, topic, adv) {
  markMapDot(slug);
  showToast(advanceLines(adv).join(" "));
  if (adv.split_module && !adv.course_done) {
    splitModule(slug, Number(adv.split_module), { focus: true, name: adv.split_module_name || "" });
  }
}

async function splitModule(slug, moduleNo, { focus = false, name = "" } = {}) {
  const key = `${slug}:${moduleNo}`;
  if (!slug || !moduleNo || state.splitBusy.has(key)) return;
  state.splitBusy.add(key);
  const isCurrent = () => state.currentCourse?.slug === slug;
  const modName = name || (state.currentCourse?.modules || []).find((m) => m.no === moduleNo)?.name || `module ${moduleNo}`;
  if (isCurrent()) renderSkillMap();
  try {
    const body = { module_no: moduleNo };
    if (focus) body.focus = true;
    const updated = await api(`/api/courses/${encodeURIComponent(slug)}/split`, { method: "POST", body: JSON.stringify(body) });
    state.splitBusy.delete(key);
    const first = focus ? updated.focus_unit : "";
    const unit = (updated.modules || []).flatMap((m) => m.units || []).find((u) => u.unit_code === first);
    const text = `Module ${moduleNo} is ready — now on ${first}${unit ? ` · ${unit.name}` : ""}`;
    if (isCurrent()) {
      state.currentCourse = updated;
      if (focus) {
        state.mapFlash = { slug, unit: first };
        addSystemLine(slug, text);
      }
      renderCourseStudio();
      if (focus) markMapDot(slug);
    }
    if (focus) showToast(text);
    else showToast(`Module ${moduleNo} split into units`);
  } catch (err) {
    state.splitBusy.delete(key);
    if (isCurrent()) renderSkillMap();
    showToast(err.message, true);
  } finally {
    state.splitBusy.delete(key);
    loadDashboard().catch(() => {});
  }
}

// ---------- Catalog ----------

async function openCatalogModal() {
  $("modal-catalog").classList.remove("hidden");
  state.catalogAt = 0;
  $("catalog-list").textContent = "Loading...";
  try {
    state.catalog = await api("/api/catalog");
    renderCatalog();
  } catch (err) {
    $("catalog-list").textContent = "";
    showToast(err.message, true);
  }
}

// Catalogs nest (parent_id); the course outlines inside a catalog are flat.
// The modal is a drill-down: it shows one catalog level at a time, with a breadcrumb.
function catalogPath(id) {
  const byId = new Map((state.catalog?.catalogs || []).map((c) => [c.id, c]));
  const path = [];
  for (let c = byId.get(id); c && path.length < 50; c = byId.get(c.parent_id)) path.unshift(c);
  return path;
}

function renderCatalog() {
  const cat = state.catalog || { catalogs: [], courses: [] };
  if (state.catalogAt && !cat.catalogs.some((c) => c.id === state.catalogAt)) state.catalogAt = 0;
  const at = state.catalogAt || 0;
  const have = new Set((state.dashboard?.courses || []).map((c) => String(c.topic || "").trim().toLowerCase()));
  const path = catalogPath(at);
  const countIn = (id) => {
    const subs = cat.catalogs.filter((c) => c.parent_id === id);
    return { subs: subs.length, courses: cat.courses.filter((c) => c.catalog_id === id).length };
  };

  $("catalog-crumbs").innerHTML =
    `<button type="button" class="catalog-crumb" data-cat-open="0" ${at ? "" : 'aria-current="page"'}>All catalogs</button>` +
    path
      .map(
        (c, i) =>
          `<span aria-hidden="true">/</span><button type="button" class="catalog-crumb" data-cat-open="${c.id}" ${i === path.length - 1 ? 'aria-current="page"' : ""}>${escapeHtml(c.name)}</button>`,
      )
      .join("");

  $("btn-catalog-course-new").classList.toggle("hidden", !at);
  $("btn-catalog-del").classList.toggle("hidden", !at);
  $("btn-catalog-new").textContent = at ? "+ Sub-catalog" : "+ New catalog";

  const folders = cat.catalogs
    .filter((c) => (c.parent_id ?? 0) === at)
    .map((c) => {
      const n = countIn(c.id);
      return `<button type="button" class="catalog-folder" data-cat-open="${c.id}">
        <strong>${escapeHtml(c.name)}</strong>
        <span class="catalog-meta">${n.subs} catalogs · ${n.courses} courses</span>
      </button>`;
    })
    .join("");

  const card = (c) => {
    const units = c.modules.reduce((n, m) => n + m.units.length, 0);
    const added = have.has(c.topic.toLowerCase());
    const mods = c.modules
      .map((m) => `<li>${escapeHtml(m.name)}<ul>${m.units.map((u) => `<li>${escapeHtml(u)}</li>`).join("")}</ul></li>`)
      .join("");
    return `<article class="catalog-card">
        <div class="catalog-card-head">
          <div>
            <h3>${escapeHtml(c.topic)}</h3>
            <div class="catalog-meta">${c.modules.length} modules · ${units} units</div>
          </div>
          <div class="catalog-actions">
            <button class="btn btn-ghost" type="button" data-cc-del="${c.id}" aria-label="Remove ${escapeHtml(c.topic)} from catalog">Remove</button>
            <button class="btn btn-primary" type="button" data-cc-add="${c.id}" ${added ? "disabled" : ""}>${added ? "Added" : "Add"}</button>
          </div>
        </div>
        ${c.goal ? `<p class="catalog-goal">${escapeHtml(c.goal)}</p>` : ""}
        <details><summary>Show outline</summary><ol>${mods}</ol></details>
      </article>`;
  };
  const cards = cat.courses.filter((c) => c.catalog_id === at).map(card).join("");

  let body = "";
  if (folders) body += `<div class="catalog-folders">${folders}</div>`;
  body += cards;
  if (!body) {
    body = at
      ? '<p class="catalog-empty">This catalog is empty. Add a course outline or a sub-catalog.</p>'
      : '<p class="catalog-empty">No catalogs yet. Use "+ New catalog" to create the first one.</p>';
  }
  $("catalog-list").innerHTML = body;
  renderSidebarCatalogs();
}

function parseCatalogOutline(text) {
  const modules = [];
  for (const raw of String(text || "").split(/\r?\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const unit = line.match(/^[-*\u2022]\s*(.+)$/);
    if (unit) {
      if (!modules.length) modules.push({ name: "Module 1", units: [] });
      modules[modules.length - 1].units.push(unit[1].trim());
    } else {
      modules.push({ name: line, units: [] });
    }
  }
  return modules.filter((m) => m.units.length);
}

function showCatalogForm(which) {
  const forms = { catalog: "form-catalog", course: "form-catalog-course" };
  for (const [k, id] of Object.entries(forms)) {
    const open = k === which;
    $(id).classList.toggle("hidden", !open);
    if (k === "catalog") $("btn-catalog-new").setAttribute("aria-expanded", String(open));
    else $("btn-catalog-course-new").setAttribute("aria-expanded", String(open));
  }
  $("cat-error").classList.add("hidden");
  $("cc-error").classList.add("hidden");
  if (which === "catalog") $("cat-name").focus();
  else if (which === "course") $("cc-topic").focus();
}

function openCatalogAt(id) {
  state.catalogAt = id;
  showCatalogForm(null);
  renderCatalog();
}

async function saveCatalog(e) {
  e.preventDefault();
  const btn = $("btn-catalog-save");
  if (btn.disabled) return;
  const name = $("cat-name").value.trim();
  if (!name) {
    $("cat-error").textContent = "Catalog name is required";
    $("cat-error").classList.remove("hidden");
    return;
  }
  btn.disabled = true;
  try {
    const parent = state.catalogAt || "";
    const res = await api("/api/catalog", {
      method: "POST",
      body: JSON.stringify({ name, ...(parent ? { parent_id: Number(parent) } : {}) }),
    });
    state.catalog.catalogs.push(res.catalog);
    $("form-catalog").reset();
    showCatalogForm(null);
    renderCatalog();
    showToast(`Catalog "${name}" created`);
  } catch (err) {
    $("cat-error").textContent = err.message;
    $("cat-error").classList.remove("hidden");
  } finally {
    btn.disabled = false;
  }
}

async function saveCatalogCourse(e) {
  e.preventDefault();
  const btn = $("btn-cc-save");
  if (btn.disabled) return;
  const fail = (msg) => {
    $("cc-error").textContent = msg;
    $("cc-error").classList.remove("hidden");
  };
  const topic = $("cc-topic").value.trim();
  const modules = parseCatalogOutline($("cc-outline").value);
  if (!topic) return fail("Course name is required");
  if (!modules.length) return fail("Add at least one module with one unit");
  btn.disabled = true;
  try {
    const res = await api(`/api/catalog/${state.catalogAt}/courses`, {
      method: "POST",
      body: JSON.stringify({ topic, goal: $("cc-goal").value.trim(), modules }),
    });
    state.catalog.courses.push(res.course);
    $("form-catalog-course").reset();
    showCatalogForm(null);
    renderCatalog();
    showToast(`"${topic}" saved to catalog`);
  } catch (err) {
    fail(err.message);
  } finally {
    btn.disabled = false;
  }
}

async function deleteCatalogNode(id, btn) {
  const cat = state.catalog;
  const ids = new Set([id]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const c of cat.catalogs) if (c.parent_id != null && ids.has(c.parent_id) && !ids.has(c.id)) ids.add(c.id), (grew = true);
  }
  const inside = cat.courses.filter((c) => ids.has(c.catalog_id)).length;
  const subs = ids.size - 1;
  if ((inside || subs) && !confirm(`Delete this catalog with ${subs} inner catalog(s) and ${inside} course outline(s)? Your own courses are not touched.`)) return;
  btn.disabled = true;
  try {
    await api(`/api/catalog/${id}`, { method: "DELETE" });
    cat.catalogs = cat.catalogs.filter((c) => !ids.has(c.id));
    cat.courses = cat.courses.filter((c) => !ids.has(c.catalog_id));
    renderCatalog();
  } catch (err) {
    btn.disabled = false;
    showToast(err.message, true);
  }
}

async function deleteCatalogCourse(id, btn) {
  btn.disabled = true;
  try {
    await api(`/api/catalog/courses/${id}`, { method: "DELETE" });
    state.catalog.courses = state.catalog.courses.filter((c) => c.id !== id);
    renderCatalog();
  } catch (err) {
    btn.disabled = false;
    showToast(err.message, true);
  }
}

async function addCatalogCourse(id, btn) {
  const c = (state.catalog?.courses || []).find((x) => x.id === id);
  if (!c || btn.disabled) return;
  btn.disabled = true;
  btn.textContent = "Adding...";
  try {
    const res = await api("/api/courses", {
      method: "POST",
      body: JSON.stringify({
        topic: c.topic,
        goal: c.goal,
        auto_generate: false,
        modules: c.modules.map((m) => ({ name: m.name, units: m.units.map((name) => ({ name })) })),
      }),
    });
    closeModal("modal-catalog");
    try {
      await loadDashboard();
    } catch (err) {
      showToast(err.message, true);
    }
    showToast(`Course "${res.course.topic}" added`);
    await openCourse(res.course.slug);
    if (state.currentCourse?.slug === res.course.slug) openDiagnostic(res.course.slug, res.course.topic);
  } catch (err) {
    btn.disabled = false;
    btn.textContent = "Add";
    showToast(err.message, true);
  }
}

// ---------- Modals ----------

function openCreateModal(presetParentSlug = null) {
  $("modal-create").classList.remove("hidden");
  populateParentSelect($("nc-parent"), { selected: presetParentSlug || "" });
}

function setSettingsCategory(cat) {
  document.querySelectorAll("[data-settings-cat]").forEach((btn) => {
    const isAct = btn.dataset.settingsCat === cat;
    btn.classList.toggle("active", isAct);
    btn.setAttribute("aria-selected", isAct ? "true" : "false");
  });
  document.querySelectorAll(".settings-pane").forEach((pane) => {
    pane.classList.toggle("active", pane.id === `settings-cat-${cat}`);
  });
  if (cat === "data" && !$("modal-settings").classList.contains("hidden")) loadBackups();
}

// ---------- Data & backups ----------

const backupsUi = { data: null, showAll: false, loading: false, busy: false };
const BACKUP_KINDS = {
  auto: "Auto",
  manual: "Manual",
  "pre-migration": "Before update",
  "pre-restore": "Before restore",
};
const BACKUP_VISIBLE = 8;
let reapplyAllPrefs = () => {};

function parseBackupDate(iso) {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? null : d;
}
function fmtBackupAbs(iso) {
  const d = parseBackupDate(iso);
  if (!d) return String(iso || "");
  const day = d.toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric" });
  const time = d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", hour12: false });
  return `${day} ${time}`;
}
function fmtBackupRel(iso) {
  const d = parseBackupDate(iso);
  if (!d) return "";
  const sec = Math.max(0, Math.round((Date.now() - d.getTime()) / 1000));
  if (sec < 60) return "just now";
  const units = [["day", 86400], ["hour", 3600], ["minute", 60]];
  for (const [name, n] of units) {
    if (sec >= n) {
      const v = Math.floor(sec / n);
      return `${v} ${name}${v === 1 ? "" : "s"} ago`;
    }
  }
  return "";
}
function fmtBackupSize(bytes) {
  const n = Number(bytes) || 0;
  if (n >= 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} KB`;
}

function setDataError(msg) {
  const el = $("data-error");
  el.textContent = msg || "";
  el.classList.toggle("hidden", !msg);
}

function setDataBusy(on) {
  backupsUi.busy = on;
  const pane = $("settings-cat-data");
  pane.classList.toggle("is-busy", on);
  pane.setAttribute("aria-busy", on ? "true" : "false");
  pane.querySelectorAll("button").forEach((b) => { b.disabled = on; });
  $("modal-settings").dataset.busy = on ? "1" : "0";
  if (!on) renderSync();
}

// ---------- Git sync (Settings -> Data) ----------

const syncUi = { data: null, error: "" }; // error: message of the last failed action in this block

function setSyncError(msg) {
  const el = $("sync-error");
  el.textContent = msg || "";
  el.classList.toggle("hidden", !msg);
}

function syncDirty() {
  const d = syncUi.data;
  if (!d) return false;
  return $("sync-url").value.trim() !== (d.remote_url || "") || $("sync-enabled").checked !== Boolean(d.enabled);
}

function renderSync() {
  const d = syncUi.data;
  const status = $("sync-status");
  if (!d) {
    status.textContent = "";
    return;
  }
  const noGit = !d.git_available;
  const hasUrl = Boolean(d.remote_url);
  let text = "Never synced";
  if (noGit) text = "Git is not installed on this machine";
  else if (d.last_at) {
    const when = `${fmtBackupRel(d.last_at)} \u00b7 ${fmtBackupAbs(d.last_at)}`;
    const commit = d.last_commit ? ` \u00b7 commit ${d.last_commit}` : "";
    if (d.last_status === "error") text = `Last sync failed ${when}`;
    else if (d.last_status === "up_to_date") text = `Up to date \u00b7 checked ${when}${commit}`;
    else text = `Last sync: ${when}${commit}`;
  }
  status.textContent = text;
  setSyncError(syncUi.error || (d.last_status === "error" ? d.last_error || "Sync failed" : ""));
  const busy = backupsUi.busy;
  $("sync-url").disabled = noGit || busy;
  $("sync-enabled").disabled = noGit || busy;
  $("btn-sync-save").disabled = noGit || busy || !syncDirty();
  $("btn-sync-now").disabled = noGit || busy || !hasUrl;
  $("btn-sync-restore").disabled = noGit || busy || !hasUrl;
}

function applySync(d) {
  syncUi.data = d;
  $("sync-url").value = d.remote_url || "";
  $("sync-enabled").checked = Boolean(d.enabled);
  renderSync();
}

async function loadSync() {
  try {
    applySync(await api("/api/sync"));
  } catch (err) {
    $("sync-status").textContent = "";
    setSyncError(`Could not load the sync status: ${err.message}`);
  }
}

// Runs a sync action under the pane's busy guard, with its errors shown in the sync block.
async function syncRun(fn) {
  if (backupsUi.busy) return;
  syncUi.error = "";
  setDataBusy(true);
  setSyncError("");
  try {
    await fn();
  } catch (err) {
    syncUi.error = err.message;
  } finally {
    setDataBusy(false);
  }
}

function bindSyncEvents() {
  $("sync-url").addEventListener("input", renderSync);
  $("sync-enabled").addEventListener("change", renderSync);
  $("btn-sync-save").addEventListener("click", () =>
    syncRun(async () => {
      const body = { remote_url: $("sync-url").value.trim(), enabled: $("sync-enabled").checked };
      applySync(await api("/api/sync/config", { method: "POST", body: JSON.stringify(body) }));
      showToast("Sync settings saved");
    }),
  );
  $("btn-sync-now").addEventListener("click", () => {
    const btn = $("btn-sync-now");
    btn.textContent = "Syncing\u2026";
    syncRun(async () => {
      try {
        const d = await api("/api/sync/run", { method: "POST", body: "{}" });
        applySync(d);
        if (d.last_status === "ok") showToast("Synced");
        else if (d.last_status === "up_to_date") showToast("Already up to date");
      } catch (err) {
        if (err.status === 409) showToast("A sync is already running");
        else throw err;
      }
    }).finally(() => {
      btn.textContent = "Sync now";
    });
  });
  $("btn-sync-restore").addEventListener("click", () => {
    if (!confirm("Replace all current courses and progress with the copy in the Git repository? A safety backup of the current state is made first.")) return;
    syncRun(async () => {
      const res = await api("/api/sync/restore", { method: "POST", body: "{}" });
      backupsUi.data = null;
      resetAfterRestore();
      showToast(`Restored from Git \u2014 ${res.courses ?? 0} courses`);
      await Promise.all([prefs.load().then((ok) => { if (ok) reapplyAllPrefs(); }), loadDashboard().catch((e) => showToast(e.message, true))]);
    });
  });
}

async function loadBackups() {
  loadSync();
  if (backupsUi.loading) return;
  backupsUi.loading = true;
  const list = $("data-list");
  if (!backupsUi.data) {
    list.innerHTML = `<div class="data-state">Loading backups...</div>`;
  }
  try {
    backupsUi.data = await api("/api/backups");
    setDataError("");
    renderBackups();
  } catch (err) {
    if (!backupsUi.data) {
      list.innerHTML = `<div class="data-state" role="alert"><span>${escapeHtml(err.message)}</span><button class="btn btn-secondary btn-sm" type="button" data-backup-act="retry">Retry</button></div>`;
    } else {
      setDataError(err.message);
    }
  } finally {
    backupsUi.loading = false;
  }
}

function renderBackups() {
  const d = backupsUi.data;
  if (!d) return;
  const items = Array.isArray(d.backups) ? d.backups : [];
  const last = items[0];
  $("data-status").innerHTML =
    `<strong>Automatic backups: ${d.auto_enabled ? "on, daily" : "off"}</strong>` +
    `<span>${last ? `Last backup: ${escapeHtml(fmtBackupRel(last.created_at))} \u00b7 ${escapeHtml(fmtBackupAbs(last.created_at))}` : "No backups yet"}</span>`;
  $("data-dir").textContent = d.dir || "";
  const list = $("data-list");
  if (!items.length) {
    list.innerHTML = `<p class="data-empty">No backups yet.</p>`;
    return;
  }
  const shown = backupsUi.showAll ? items : items.slice(0, BACKUP_VISIBLE);
  const rows = shown.map((b) => {
    const kind = BACKUP_KINDS[b.kind] || b.kind;
    const cls = b.kind === "manual" ? "badge-violet" : b.kind === "auto" ? "badge-muted" : "badge-warn";
    const name = escapeHtml(b.name);
    return `<div class="data-row">
      <div class="data-row-main">
        <span class="data-row-date">${escapeHtml(fmtBackupAbs(b.created_at))}</span>
        <span class="badge ${cls}">${escapeHtml(kind)}</span>
        <span class="data-row-size">${fmtBackupSize(b.size_bytes)}</span>
      </div>
      <div class="data-row-actions">
        <button class="btn btn-ghost btn-sm" type="button" data-backup-act="download" data-name="${name}">Download</button>
        <button class="btn btn-ghost btn-sm" type="button" data-backup-act="restore" data-name="${name}">Restore</button>
        <button class="btn btn-ghost btn-sm btn-danger-text" type="button" data-backup-act="delete" data-name="${name}">Delete</button>
      </div>
    </div>`;
  });
  let toggle = "";
  if (items.length > BACKUP_VISIBLE) {
    toggle = `<button class="btn btn-ghost btn-sm" type="button" data-backup-act="toggle-all">${backupsUi.showAll ? "Show fewer" : `Show all (${items.length})`}</button>`;
  }
  list.innerHTML = rows.join("") + toggle;
}

async function downloadFile(url, fallbackName) {
  const res = await fetch(url);
  if (!res.ok) {
    const data = await res.json().catch(() => ({}));
    throw new Error(data.error || `Download failed (${res.status})`);
  }
  const cd = res.headers.get("Content-Disposition") || "";
  const m = /filename\*=UTF-8''([^;]+)|filename="?([^";]+)"?/i.exec(cd);
  let filename = fallbackName;
  if (m) {
    try { filename = decodeURIComponent(m[1] || m[2]); } catch { filename = m[1] || m[2]; }
  }
  const blob = await res.blob();
  const href = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = href;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(href), 2000);
  return filename;
}

async function dataRun(fn) {
  if (backupsUi.busy) return;
  setDataBusy(true);
  setDataError("");
  try {
    await fn();
  } catch (err) {
    setDataError(err.message);
  } finally {
    setDataBusy(false);
  }
}

function backupByName(name) {
  return (backupsUi.data?.backups || []).find((b) => b.name === name);
}

async function restoreBackup(name) {
  const b = backupByName(name);
  const when = b ? fmtBackupAbs(b.created_at) : name;
  if (!confirm(`Restore the backup from ${when}? Your current data is replaced. A safety backup of the current state is made first.`)) return;
  await dataRun(async () => {
    const res = await api("/api/backups/restore", { method: "POST", body: JSON.stringify({ name }) });
    backupsUi.data = null;
    resetAfterRestore();
    showToast(`Backup restored \u2014 ${res.courses ?? 0} courses`);
    await Promise.all([prefs.load().then((ok) => { if (ok) reapplyAllPrefs(); }), loadDashboard().catch((e) => showToast(e.message, true))]);
  });
}

function resetAfterRestore() {
  $("modal-settings").dataset.busy = "0";
  ["modal-settings", "modal-course-edit", "modal-diagnostic", "modal-create", "modal-catalog"].forEach((id) => {
    $(id)?.classList.add("hidden");
    if ($(id)) $(id).dataset.busy = "0";
  });
  state.currentCourse = null;
  state.dashboard = null;
  state.sysLines.clear();
  state.viewedUnit.clear();
  state.chatView.clear();
  showView("dashboard");
}

async function handleBackupAction(act, name) {
  if (act === "retry") return loadBackups();
  if (act === "toggle-all") {
    backupsUi.showAll = !backupsUi.showAll;
    return renderBackups();
  }
  if (act === "download") {
    return dataRun(async () => {
      const fname = await downloadFile(`/api/backups/${encodeURIComponent(name)}/download`, name);
      showToast(`Downloaded ${fname}`);
    });
  }
  if (act === "restore") return restoreBackup(name);
  if (act === "delete") {
    if (!confirm("Delete this backup? This cannot be undone.")) return;
    return dataRun(async () => {
      await api(`/api/backups/${encodeURIComponent(name)}`, { method: "DELETE" });
      backupsUi.data = await api("/api/backups");
      renderBackups();
    });
  }
}

function bindDataEvents() {
  $("data-list").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-backup-act]");
    if (!btn || btn.disabled || backupsUi.busy) return;
    handleBackupAction(btn.dataset.backupAct, btn.dataset.name);
  });
  $("btn-backup-now").addEventListener("click", () =>
    dataRun(async () => {
      await api("/api/backups", { method: "POST", body: "{}" });
      showToast("Backup created");
      backupsUi.data = await api("/api/backups");
      renderBackups();
    }),
  );
  $("btn-export-json").addEventListener("click", () =>
    dataRun(async () => {
      const fname = await downloadFile("/api/export.json", "aristotle-export.json");
      showToast(`Exported ${fname} (Downloads)`);
    }),
  );
  $("btn-data-copy").addEventListener("click", async () => {
    const text = $("data-dir").textContent;
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      showToast("Path copied");
    } catch {
      const r = document.createRange();
      r.selectNodeContents($("data-dir"));
      const sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(r);
      showToast("Press Ctrl/Cmd+C to copy the path", true);
    }
  });
}

function openSettingsModal(defaultCat = "ai") {
  renderSettingsModal();
  const hasCourse = Boolean(state.currentCourse);
  $("settings-course-empty")?.classList.toggle("hidden", hasCourse);
  $("settings-course-controls")?.classList.toggle("hidden", !hasCourse);
  if (hasCourse) {
    renderSettingsParentSelect();
    $("course-tone-select").value = state.currentCourse.tone || "balanced";
    const tgt = String(state.currentCourse.target || 80);
    if ($("course-target-select")) $("course-target-select").value = tgt;
    const minSel = $("course-minutes-select");
    if (minSel) {
      const m = String(Number(state.currentCourse.minutes) || 45);
      if (![...minSel.options].some((o) => o.value === m)) {
        const opt = document.createElement("option");
        opt.value = m;
        opt.textContent = `${m} min`;
        minSel.appendChild(opt);
      }
      minSel.value = m;
    }
  }
  setSettingsCategory(defaultCat);
  $("modal-settings").classList.remove("hidden");
  if (defaultCat === "data") loadBackups();
}

function renderSettingsParentSelect() {
  const sel = $("course-parent-select");
  const c = state.currentCourse;
  if (!sel || !c) return;
  const tree = buildCourseTree(state.dashboard?.courses);
  const exclude = descendantSlugs(tree, c.slug);
  exclude.add(c.slug);
  populateParentSelect(sel, { exclude, selected: c.parent_slug || "" });
}

function closeModal(id) {
  const el = $(id);
  if (!el || el.dataset.busy === "1") return;
  if (id === "modal-course-edit") {
    requestCloseCourseEdit();
    return;
  }
  if (id === "modal-diagnostic" && !el.classList.contains("hidden")) dgPersistOnClose();
  el.classList.add("hidden");
}

// ---------- Edit course dialog ----------

const CE_LIMITS = { name: 120, goal: 300, modules: 20, units: 12 };
const CE_ICONS = {
  up: `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 15 12 9 18 15"></polyline></svg>`,
  down: `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9"></polyline></svg>`,
};

let ce = null; // open dialog state: { slug, hasOutline, draft, origJson, origOutlineJson, touched, submitted, saving, opener }
let ceKey = 0;

function ceNormalize(topic, goal, modules) {
  return {
    topic: topic.trim(),
    goal: goal.trim(),
    modules: modules
      ? modules.map((m) => ({ id: m.id ?? null, name: m.name.trim(), units: m.units.map((u) => ({ id: u.id ?? null, name: u.name.trim() })) }))
      : null,
  };
}

function ceCollect() {
  return ceNormalize($("ce-topic").value, $("ce-goal").value, ce.hasOutline ? ce.draft.modules : null);
}

function ceOutlineChanged(data = ceCollect()) {
  return ce.hasOutline && JSON.stringify(data.modules) !== ce.origOutlineJson;
}

function ceDirty() {
  return Boolean(ce) && JSON.stringify(ceCollect()) !== ce.origJson;
}

function openCourseEditModal() {
  const c = state.currentCourse;
  if (!c) return;
  const hasOutline = !c.is_container;
  const mods = hasOutline
    ? (c.modules || []).map((m) => ({
        k: ++ceKey,
        id: m.id ?? null,
        name: m.name || "",
        units: (m.units || []).map((u) => ({ k: ++ceKey, id: u.id ?? null, name: u.name || "", score: Number(u.score) || 0 })),
      }))
    : [];
  ce = {
    slug: c.slug,
    hasOutline,
    draft: { modules: mods },
    touched: new Set(),
    submitted: false,
    saving: false,
    opener: document.activeElement,
  };
  $("ce-topic").value = c.topic || "";
  $("ce-goal").value = c.goal || "";
  const orig = ceNormalize($("ce-topic").value, $("ce-goal").value, hasOutline ? mods : null);
  ce.origJson = JSON.stringify(orig);
  ce.origOutlineJson = JSON.stringify(orig.modules);
  const alertEl = $("ce-alert");
  alertEl.textContent = "";
  alertEl.classList.add("hidden");
  for (const id of ["ce-topic", "ce-goal"]) ceSetError($(id), $(`${id}-err`), "");
  $("ce-container-note").classList.toggle("hidden", hasOutline);
  $("ce-outline-section").classList.toggle("hidden", !hasOutline);
  $("ce-outline-note").classList.toggle("hidden", !(hasOutline && c.needs_outline));
  ceRenderOutline();
  ceUpdate();
  $("modal-course-edit").classList.remove("hidden");
  $("ce-topic").focus();
}

function ceHide() {
  const el = $("modal-course-edit");
  const opener = ce?.opener;
  delete el.dataset.busy;
  el.classList.add("hidden");
  ce = null;
  if (opener && opener.isConnected && typeof opener.focus === "function") opener.focus();
}

function requestCloseCourseEdit() {
  if (!ce || ce.saving) return;
  if (ceDirty() && !confirm("Discard unsaved changes?")) return;
  ceHide();
}

function ceUpdate() {
  if (!ce) return;
  const dirty = ceDirty();
  const status = $("ce-status");
  status.textContent = ce.saving ? "Saving…" : dirty ? "Unsaved changes" : "No changes";
  status.classList.toggle("dirty", dirty && !ce.saving);
  $("btn-ce-save").disabled = ce.saving || !dirty;
  $("ce-goal-count").textContent = `${$("ce-goal").value.length}/${CE_LIMITS.goal}`;
}

function ceSetError(input, errEl, msg) {
  if (!input || !errEl) return;
  errEl.textContent = msg;
  errEl.classList.toggle("hidden", !msg);
  if (msg) {
    input.setAttribute("aria-invalid", "true");
    input.setAttribute("aria-describedby", errEl.id);
  } else {
    input.removeAttribute("aria-invalid");
    if (input.id === "ce-goal") input.setAttribute("aria-describedby", "ce-goal-count");
    else input.removeAttribute("aria-describedby");
  }
}

function ceNameError(value, what) {
  const v = value.trim();
  if (!v) return `Enter a ${what} name.`;
  if (v.length > CE_LIMITS.name) return `Use at most ${CE_LIMITS.name} characters.`;
  return "";
}

// Validates one field and shows/clears its message. Returns true when valid.
function ceCheckField(input) {
  if (input.id === "ce-topic") {
    const v = input.value.trim();
    const msg = !v ? "Enter a course title." : v.length > CE_LIMITS.name ? `Use at most ${CE_LIMITS.name} characters.` : "";
    ceSetError(input, $("ce-topic-err"), msg);
    return !msg;
  }
  if (input.id === "ce-goal") {
    const msg = input.value.trim().length > CE_LIMITS.goal ? `Use at most ${CE_LIMITS.goal} characters.` : "";
    ceSetError(input, $("ce-goal-err"), msg);
    return !msg;
  }
  const isUnit = input.dataset.kind === "unit";
  const msg = ceNameError(input.value, isUnit ? "unit" : "module");
  ceSetError(input, input.closest(".ce-row")?.querySelector(".ce-err"), msg);
  return !msg;
}

// Checks every field; returns the first invalid input (or null).
function ceValidateAll() {
  const inputs = [$("ce-topic"), $("ce-goal"), ...(ce.hasOutline ? $("ce-outline").querySelectorAll(".ce-name") : [])];
  let first = null;
  for (const inp of inputs) {
    if (!ceCheckField(inp) && !first) first = inp;
  }
  return first;
}

function ceFindUnit(uk) {
  const mods = ce.draft.modules;
  for (let mi = 0; mi < mods.length; mi++) {
    const ui = mods[mi].units.findIndex((u) => u.k === uk);
    if (ui >= 0) return { mi, ui };
  }
  return null;
}

function ceRenderOutline() {
  const mods = ce.draft.modules;
  const atModLimit = mods.length >= CE_LIMITS.modules;
  const btnHtml = (act, label, icon, attrs, disabled) =>
    `<button class="icon-btn" type="button" data-act="${act}" ${attrs} aria-label="${escapeHtml(label)}" title="${escapeHtml(label)}"${disabled ? ` aria-disabled="true"` : ""}>${icon}</button>`;
  $("ce-outline").innerHTML = mods
    .map((m, mi) => {
      const mName = m.name.trim() || `module ${mi + 1}`;
      const ma = `data-mk="${m.k}"`;
      const units = m.units
        .map((u, ui) => {
          const uName = u.name.trim() || `unit ${mi + 1}.${ui + 1}`;
          const ua = `data-uk="${u.k}"`;
          const first = mi === 0 && ui === 0;
          const last = mi === mods.length - 1 && ui === m.units.length - 1;
          return `<li class="ce-unit"><div class="ce-row">
            <span class="ce-code" aria-hidden="true">${mi + 1}.${ui + 1}</span>
            <input class="ce-name" type="text" maxlength="120" data-kind="unit" ${ua} value="${escapeHtml(u.name)}" aria-label="Unit ${mi + 1}.${ui + 1} name" />
            ${u.score > 0 ? `<span class="ce-score" title="Current score">${u.score}%</span>` : ""}
            <span class="ce-actions">
              ${btnHtml("u-up", `Move unit ${uName} up`, CE_ICONS.up, ua, first)}
              ${btnHtml("u-down", `Move unit ${uName} down`, CE_ICONS.down, ua, last)}
              ${btnHtml("u-del", `Delete unit ${uName}`, SB_ICONS.trash, ua, false)}
            </span>
            <span class="field-error ce-err hidden" id="ce-err-${u.k}"></span>
          </div></li>`;
        })
        .join("");
      return `<li class="ce-mod"><div class="ce-row">
          <span class="ce-num" aria-hidden="true">${mi + 1}</span>
          <input class="ce-name" type="text" maxlength="120" data-kind="module" ${ma} value="${escapeHtml(m.name)}" aria-label="Module ${mi + 1} name" />
          <span class="ce-actions">
            ${btnHtml("m-up", `Move module ${mName} up`, CE_ICONS.up, ma, mi === 0)}
            ${btnHtml("m-down", `Move module ${mName} down`, CE_ICONS.down, ma, mi === mods.length - 1)}
            ${btnHtml("m-del", `Delete module ${mName}`, SB_ICONS.trash, ma, false)}
          </span>
          <span class="field-error ce-err hidden" id="ce-err-${m.k}"></span>
        </div>
        <ul class="ce-units">${units}</ul>
        <button class="btn btn-secondary btn-sm ce-add" type="button" data-act="u-add" ${ma} aria-label="Add unit to ${escapeHtml(mName)}"${m.units.length >= CE_LIMITS.units ? ` aria-disabled="true"` : ""}>+ Add unit</button>
      </li>`;
    })
    .join("");
  const addMod = $("ce-add-module");
  if (atModLimit) addMod.setAttribute("aria-disabled", "true");
  else addMod.removeAttribute("aria-disabled");
  $("ce-outline").querySelectorAll(".ce-name").forEach((inp) => {
    const k = Number(inp.dataset.mk || inp.dataset.uk);
    if (ce.touched.has(k) || ce.submitted) ceCheckField(inp);
  });
}

function ceFocus(selector) {
  const el = $("ce-outline").querySelector(selector) || (selector.includes("m-add") ? $("ce-add-module") : null);
  el?.focus();
}

function ceOutlineAction(btn) {
  if (btn.getAttribute("aria-disabled") === "true") return;
  const act = btn.dataset.act;
  const mods = ce.draft.modules;
  const mk = Number(btn.dataset.mk);
  const uk = Number(btn.dataset.uk);
  const mi = mods.findIndex((m) => m.k === mk);
  let focusSel = null;

  if (act === "m-add") {
    if (mods.length >= CE_LIMITS.modules) return;
    const m = { k: ++ceKey, id: null, name: "", units: [] };
    mods.push(m);
    focusSel = `.ce-name[data-mk="${m.k}"]`;
  } else if (act === "u-add") {
    const m = mods[mi];
    if (!m || m.units.length >= CE_LIMITS.units) return;
    const u = { k: ++ceKey, id: null, name: "", score: 0 };
    m.units.push(u);
    focusSel = `.ce-name[data-uk="${u.k}"]`;
  } else if (act === "m-up" || act === "m-down") {
    const to = act === "m-up" ? mi - 1 : mi + 1;
    if (mi < 0 || to < 0 || to >= mods.length) return;
    [mods[mi], mods[to]] = [mods[to], mods[mi]];
    focusSel = `[data-act="${act}"][data-mk="${mk}"]`;
  } else if (act === "m-del") {
    if (mi < 0) return;
    mods.splice(mi, 1);
    focusSel = mods.length
      ? `.ce-name[data-mk="${mods[Math.min(mi, mods.length - 1)].k}"]`
      : `[data-act="m-add"]`;
  } else {
    const pos = ceFindUnit(uk);
    if (!pos) return;
    const m = mods[pos.mi];
    if (act === "u-del") {
      m.units.splice(pos.ui, 1);
      focusSel = m.units.length
        ? `.ce-name[data-uk="${m.units[Math.min(pos.ui, m.units.length - 1)].k}"]`
        : `[data-act="u-add"][data-mk="${m.k}"]`;
    } else {
      const [u] = m.units.splice(pos.ui, 1);
      if (act === "u-up") {
        if (pos.ui > 0) m.units.splice(pos.ui - 1, 0, u);
        else {
          const prev = mods[pos.mi - 1];
          if (!prev || prev.units.length >= CE_LIMITS.units) {
            m.units.splice(pos.ui, 0, u);
            if (prev) showToast(`Module ${pos.mi} already has ${CE_LIMITS.units} units`, true);
            return;
          }
          prev.units.push(u);
        }
      } else if (pos.ui < m.units.length) {
        m.units.splice(pos.ui + 1, 0, u);
      } else {
        const next = mods[pos.mi + 1];
        if (!next || next.units.length >= CE_LIMITS.units) {
          m.units.splice(pos.ui, 0, u);
          if (next) showToast(`Module ${pos.mi + 2} already has ${CE_LIMITS.units} units`, true);
          return;
        }
        next.units.unshift(u);
      }
      focusSel = `[data-act="${act}"][data-uk="${uk}"]`;
    }
  }
  ceRenderOutline();
  ceUpdate();
  ceFocus(focusSel);
}

async function ceSave() {
  if (!ce || ce.saving) return;
  ce.submitted = true;
  const bad = ceValidateAll();
  if (bad) {
    bad.focus();
    return;
  }
  if (!ceDirty()) return;
  const data = ceCollect();
  const body = { topic: data.topic, goal: data.goal };
  if (ceOutlineChanged(data)) {
    const keep = new Set(data.modules.flatMap((m) => m.units.map((u) => u.id)).filter((id) => id != null));
    const c = state.currentCourse;
    const lost = c && c.slug === ce.slug
      ? (c.modules || []).flatMap((m) => m.units || []).filter((u) => (Number(u.score) || 0) > 0 && !keep.has(u.id)).length
      : 0;
    if (lost > 0 && !confirm(`Delete ${lost} unit${lost === 1 ? "" : "s"} with progress? Their scores and gaps are removed.`)) return;
    body.modules = data.modules;
  }

  const slug = ce.slug;
  const dlg = ce;
  const form = $("form-course-edit");
  const controls = [...form.querySelectorAll("input, textarea, button"), $("btn-ce-close")];
  const setBusy = (busy) => {
    dlg.saving = busy;
    $("modal-course-edit").dataset.busy = busy ? "1" : "0";
    form.setAttribute("aria-busy", busy ? "true" : "false");
    controls.forEach((el) => { el.disabled = busy; });
  };
  $("ce-alert").classList.add("hidden");
  setBusy(true);
  ceUpdate();
  let res;
  try {
    res = await api(`/api/courses/${encodeURIComponent(slug)}/edit`, { method: "PUT", body: JSON.stringify(body) });
  } catch (err) {
    setBusy(false);
    ceUpdate();
    const alertEl = $("ce-alert");
    alertEl.textContent = err.message;
    alertEl.classList.remove("hidden");
    alertEl.scrollIntoView({ block: "nearest" });
    $("btn-ce-save").focus();
    return;
  }
  setBusy(false);
  ceHide();
  // Only write into state when the user is still on the course that was edited.
  if (state.currentCourse?.slug === slug) {
    try {
      const fresh = await api(`/api/courses/${encodeURIComponent(slug)}`);
      if (state.currentCourse?.slug === slug) state.currentCourse = fresh;
    } catch {
      if (state.currentCourse?.slug === slug) state.currentCourse = { ...state.currentCourse, ...res };
    }
    if (state.currentCourse?.slug === slug) renderCourseStudio();
  }
  showToast("Course saved");
  loadDashboard().catch(() => {});
}

function bindCourseEdit() {
  const modal = $("modal-course-edit");
  $("btn-course-edit").addEventListener("click", openCourseEditModal);
  $("btn-ce-close").addEventListener("click", requestCloseCourseEdit);
  $("btn-ce-cancel").addEventListener("click", requestCloseCourseEdit);
  $("form-course-edit").addEventListener("submit", (e) => {
    e.preventDefault();
    ceSave();
  });
  $("form-course-edit").addEventListener("input", (e) => {
    if (!ce) return;
    const t = e.target;
    if (t.classList.contains("ce-name")) {
      const k = Number(t.dataset.mk || t.dataset.uk);
      const item = t.dataset.kind === "unit" ? ce.draft.modules.flatMap((m) => m.units).find((u) => u.k === k) : ce.draft.modules.find((m) => m.k === k);
      if (item) item.name = t.value;
      if (t.getAttribute("aria-invalid") === "true") ceCheckField(t);
    } else if (t.id === "ce-topic" || t.id === "ce-goal") {
      if (t.getAttribute("aria-invalid") === "true") ceCheckField(t);
    }
    ceUpdate();
  });
  $("form-course-edit").addEventListener("focusout", (e) => {
    if (!ce) return;
    const t = e.target;
    if (t.classList?.contains("ce-name")) ce.touched.add(Number(t.dataset.mk || t.dataset.uk));
    if (t.id === "ce-topic" || t.id === "ce-goal" || t.classList?.contains("ce-name")) ceCheckField(t);
  });
  $("form-course-edit").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-act]");
    if (btn && ce && !ce.saving) {
      e.preventDefault();
      ceOutlineAction(btn);
    }
  });
  modal.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "s") {
      e.preventDefault();
      ceSave();
    }
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && ce && !modal.classList.contains("hidden")) {
      e.preventDefault();
      requestCloseCourseEdit();
    }
  });
  window.addEventListener("beforeunload", (e) => {
    if (ce && ceDirty()) {
      e.preventDefault();
      e.returnValue = "";
    }
  });
}

// ---------- Adaptive Setup (onboarding) ----------

const OB_LAST = 5;

function obValue(name) {
  return document.querySelector(`input[name="${name}"]:checked`)?.value || "";
}

function obAnswers() {
  return {
    goal: $("ob-goal").value.trim(),
    level: obValue("ob-level") || "beginner",
    minutes_per_day: Number(obValue("ob-minutes")) || 30,
    style: obValue("ob-style") || "balanced",
  };
}

function obCap(s) {
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function renderObSummary() {
  const a = obAnswers();
  const rows = [
    ["Goal", a.goal],
    ["Level", obCap(a.level)],
    ["Daily time", `${a.minutes_per_day} min`],
    ["Style", obCap(a.style)],
  ];
  $("ob-summary").innerHTML = rows.map(([k, v]) => `<dt>${escapeHtml(k)}</dt><dd>${escapeHtml(v)}</dd>`).join("");
}

function setObError(msg) {
  const el = $("ob-error");
  el.textContent = msg || "";
  el.classList.toggle("hidden", !msg);
}

function setObBusy(busy) {
  state.obBusy = busy;
  const overlay = $("modal-onboarding");
  if (busy) overlay.dataset.busy = "1";
  else delete overlay.dataset.busy;
  $("ob-loading").classList.toggle("hidden", !busy);
  $("form-onboarding").setAttribute("aria-busy", busy ? "true" : "false");
  for (const id of ["btn-ob-back", "btn-ob-next", "btn-ob-submit", "btn-ob-close"]) $(id).disabled = busy;
  $("form-onboarding").querySelectorAll("input, textarea, select").forEach((el) => {
    el.disabled = busy;
  });
}

function showObStep(step) {
  state.obStep = Math.max(1, Math.min(OB_LAST, step));
  const cur = state.obStep;
  document.querySelectorAll("[data-ob-step]").forEach((el) => {
    el.classList.toggle("hidden", Number(el.dataset.obStep) !== cur);
  });
  document.querySelectorAll("#ob-dots .ob-dot").forEach((dot, i) => {
    dot.classList.toggle("current", i + 1 === cur);
    dot.classList.toggle("done", i + 1 < cur);
  });
  $("ob-dots").setAttribute("aria-label", `Step ${cur} of ${OB_LAST}`);
  $("btn-ob-back").classList.toggle("hidden", cur === 1);
  $("btn-ob-next").classList.toggle("hidden", cur === OB_LAST);
  $("btn-ob-submit").classList.toggle("hidden", cur !== OB_LAST);
  if (cur === OB_LAST) renderObSummary();
  setObError("");
  const focusEl =
    cur === 1 ? $("ob-goal") : document.querySelector(`[data-ob-step="${cur}"] input:checked, [data-ob-step="${cur}"] select`);
  focusEl?.focus();
}

function obNext() {
  if (state.obBusy || state.obStep >= OB_LAST) return;
  if (state.obStep === 1 && !$("ob-goal").value.trim()) {
    setObError("Tell us what you want to achieve to continue.");
    $("ob-goal").focus();
    return;
  }
  showObStep(state.obStep + 1);
}

function obBack() {
  if (state.obBusy || state.obStep <= 1) return;
  showObStep(state.obStep - 1);
}

function resetOnboarding() {
  $("form-onboarding").reset();
  setObError("");
  showObStep(1);
}

function openOnboardingModal() {
  if (!state.obBusy) showObStep(state.obStep);
  $("modal-onboarding").classList.remove("hidden");
  if (!state.obBusy) $("ob-goal").focus();
}

async function submitOnboarding() {
  if (state.obBusy) return;
  const answers = obAnswers();
  if (!answers.goal) {
    showObStep(1);
    setObError("Tell us what you want to achieve to continue.");
    return;
  }
  setObError("");
  setObBusy(true);
  let res;
  try {
    res = await api("/api/onboarding", { method: "POST", body: JSON.stringify(answers) });
  } catch (err) {
    setObBusy(false);
    setObError(err.message || "Could not build your plan. Try again.");
    return;
  }
  setObBusy(false);

  const rec = res.recommend || {};
  if (rec.theme) applyTheme(rec.theme);
  if (rec.pomodoro) {
    const btn = document.querySelector(`[data-pomo-mode="${rec.pomodoro}"]`);
    if (btn) setPomodoroMode(rec.pomodoro, Number(btn.dataset.pomoMin) || 25);
  }
  closeModal("modal-onboarding");
  resetOnboarding();
  if (res.parent?.slug) expandCourses([res.parent.slug]);
  try {
    await loadDashboard();
  } catch (err) {
    showToast(err.message, true);
  }
  const courses = res.courses || [];
  const goalTitle = res.goal?.title || answers.goal;
  showToast(`Created ${courses.length} course${courses.length === 1 ? "" : "s"} for “${goalTitle}”`);
  if (courses[0]?.slug) openCourse(courses[0].slug);
}

// ---------- Placement check (diagnostic) ----------

const dg = {
  slug: "",
  topic: "",
  mode: "modules", // topic (course has no outline yet) | modules; the start response is authoritative
  phase: "intro", // intro | loading | questions | evaluating | building | results | error
  errFrom: "", // start | finish
  questions: [],
  answers: [], // { answer, skipped } per question
  idx: 0,
  busy: false,
  token: 0, // bumps whenever the modal is bound to a fresh run; late responses are dropped
  result: null,
};

// Draft saving: one PUT at a time, the latest state wins.
const dgSave = { running: false, pending: null, warned: false };

function dgProgressText(p) {
  const total = Number(p?.total) || 0;
  const answered = Math.min(Number(p?.answered) || 0, total);
  return `${answered} of ${total} answered · ${total - answered} left`;
}

function dgIsAnswered(a) {
  return Boolean(a) && !a.skipped && String(a.answer || "").trim() !== "";
}

function dgAnsweredCount() {
  let n = 0;
  dg.questions.forEach((_, i) => {
    if (dgIsAnswered(dg.answers[i])) n += 1;
  });
  return n;
}

function dgDraftBody() {
  return JSON.stringify({
    answers: dg.questions.map((_, i) => {
      const a = dg.answers[i];
      return { answer: a ? a.answer || "" : "", skipped: a ? Boolean(a.skipped) : true };
    }),
    idx: dg.idx,
  });
}

// Mirrors server progress into the studio course and the cached dashboard/sidebar list.
function dgSetProgress(slug, progress) {
  let studio = false;
  if (state.currentCourse?.slug === slug) {
    state.currentCourse.diag_progress = progress;
    studio = true;
  }
  const row = (state.dashboard?.courses || []).find((c) => c.slug === slug);
  if (row) row.diag_progress = progress;
  if (studio) renderCourseStudio();
  if (studio || row) {
    renderSidebarCourses();
    if (row && !$("view-dashboard").classList.contains("hidden")) renderDashboard();
  }
}

function dgQueueSave() {
  if (dg.phase !== "questions" || !dg.questions.length || !dg.slug) return;
  dgSave.pending = { slug: dg.slug, mode: dg.mode, body: dgDraftBody() };
  if (!dgSave.running) dgDrainSaves();
}

async function dgDrainSaves() {
  dgSave.running = true;
  while (dgSave.pending) {
    const job = dgSave.pending;
    dgSave.pending = null;
    try {
      const res = await api(`/api/courses/${encodeURIComponent(job.slug)}/diagnostic/draft`, { method: "PUT", body: job.body });
      dgSetProgress(job.slug, { answered: res.answered, total: res.total, mode: job.mode });
    } catch (err) {
      if (err.status !== 404 && !dgSave.warned) {
        dgSave.warned = true;
        showToast("Could not save your progress", true);
      }
    }
  }
  dgSave.running = false;
}

function dgPersistOnClose() {
  if (dg.phase !== "questions") return;
  dgSaveAnswer();
  dgQueueSave();
}

function dgSaveOnHide() {
  if (dg.phase !== "questions" || !dg.questions.length || $("modal-diagnostic").classList.contains("hidden")) return;
  dgSaveAnswer();
  try {
    fetch(`/api/courses/${encodeURIComponent(dg.slug)}/diagnostic/draft`, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: dgDraftBody(),
      keepalive: true,
    }).catch(() => {});
  } catch { /* page is going away */ }
}

const DG_LEVELS = { beginner: "Beginner", intermediate: "Intermediate", advanced: "Advanced" };

function setDgError(msg) {
  const el = $("dg-error");
  el.textContent = msg || "";
  el.classList.toggle("hidden", !msg);
}

function setDgBusy(busy) {
  dg.busy = busy;
  const overlay = $("modal-diagnostic");
  if (busy) overlay.dataset.busy = "1";
  else delete overlay.dataset.busy;
  $("form-diagnostic").setAttribute("aria-busy", busy ? "true" : "false");
  $("form-diagnostic").querySelectorAll("button, textarea").forEach((el) => {
    el.disabled = busy;
  });
  $("btn-dg-close").disabled = busy;
}

function resetDiagnostic(slug, topic) {
  dg.token += 1;
  dg.slug = slug;
  dg.topic = topic || "";
  const cur = state.currentCourse;
  dg.mode = cur && cur.slug === slug && cur.needs_outline ? "topic" : "modules";
  dg.phase = "intro";
  dg.errFrom = "";
  dg.questions = [];
  dg.answers = [];
  dg.idx = 0;
  dg.result = null;
  dgSave.warned = false;
  setDgError("");
}

function dgSaveAnswer() {
  if (dg.phase !== "questions" || !dg.questions[dg.idx]) return;
  const text = $("dg-answer").value.trim();
  dg.answers[dg.idx] = { answer: text, skipped: text === "" };
}

function clampPct(v) {
  return Math.max(0, Math.min(100, Math.round(Number(v) || 0)));
}

function renderDgResults() {
  const res = dg.result || {};
  const topicMode = res.mode === "topic";
  $("dg-results").innerHTML = (res.results || [])
    .map((r) => {
      const score = clampPct(r.score);
      const title = topicMode ? r.question || r.module || "" : r.module || `Module ${r.module_no}`;
      const stage = topicMode && r.module ? `<span class="badge badge-muted">${escapeHtml(r.module)}</span>` : "";
      const nameInner = topicMode
        ? `<span class="dg-qclamp" title="${escapeHtml(title)}">${escapeHtml(title)}</span>`
        : escapeHtml(title);
      return `<li class="dg-result ${r.weak ? "weak" : ""}">
        <span class="dg-result-name">${stage}${nameInner}${r.weak ? ` <span class="badge badge-warn">Needs work</span>` : ""}</span>
        <span class="dg-result-score">${score}%</span>
        <span class="dg-bar" role="img" aria-label="Score ${score} percent"><span style="width:${score}%"></span></span>
        <p class="dg-verdict">${escapeHtml(r.verdict || "")}</p>
      </li>`;
    })
    .join("");

  const level = DG_LEVELS[res.level];
  $("dg-level").classList.toggle("hidden", !(topicMode && level));
  $("dg-level").dataset.level = topicMode && level ? res.level : "";
  $("dg-level").textContent = level ? `Your level: ${level}` : "";
  $("dg-summary").classList.toggle("hidden", !(topicMode && res.summary));
  $("dg-summary").textContent = topicMode ? res.summary || "" : "";

  // Topic mode: the generated outline. Modules mode: the sub-courses created for gaps.
  $("dg-outline-wrap").classList.toggle("hidden", !topicMode);
  $("dg-created-wrap").classList.toggle("hidden", topicMode);
  $("dg-outline").innerHTML = topicMode
    ? (res.outline || [])
        .map((m) => {
          const known = clampPct(m.known);
          const n = Number(m.unit_count) || 0;
          return `<li class="dg-outline-row">
            <span class="dg-outline-name">${escapeHtml(`${m.no}. ${m.name}`)}</span>
            <span class="module-mini-bar" role="img" aria-label="Known ${known} percent"><span style="width:${known}%"></span></span>
            <span class="dg-outline-units">${n} unit${n === 1 ? "" : "s"}</span>
          </li>`;
        })
        .join("")
    : "";
  const created = topicMode ? [] : res.created || [];
  $("dg-created").innerHTML = created.length
    ? created
        .map(
          (c) => `<button class="dg-created-row" type="button" data-dg-open="${escapeHtml(c.slug)}">
            <span>${escapeHtml(c.topic || c.slug)}</span>
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 6 15 12 9 18"></polyline></svg>
          </button>`
        )
        .join("")
    : `<p class="dg-empty">No gaps big enough to need a separate course.</p>`;
}

// Count + dots; cheap enough to run on every keystroke.
function renderDgProgress() {
  const n = dg.questions.length;
  const answered = dgAnsweredCount();
  $("dg-count").textContent = `Question ${dg.idx + 1} of ${n}`;
  $("dg-progress").textContent = `${answered} answered · ${n - answered} left`;
  $("dg-dots").innerHTML = dg.questions
    .map((_, i) => {
      const done = dgIsAnswered(dg.answers[i]);
      const cls = `ob-dot dg-dot${done ? " done" : ""}${i === dg.idx ? " current" : ""}`;
      return `<button type="button" class="${cls}" data-dg-goto="${i}" aria-label="Question ${i + 1}, ${done ? "answered" : "not answered"}"${i === dg.idx ? ` aria-current="step"` : ""}></button>`;
    })
    .join("");
}

function renderDiagnostic(focus = true) {
  const phase = dg.phase;
  const topic = dg.mode === "topic";
  const building = phase === "building";
  const uiState = phase === "error" ? (dg.errFrom === "finish" ? "questions" : "intro") : building ? "evaluating" : phase;
  document.querySelectorAll("[data-dg-state]").forEach((el) => {
    el.classList.toggle("hidden", el.dataset.dgState !== uiState);
  });
  $("modal-diagnostic-title").textContent = topic ? "Level check" : "Placement check";
  $("dg-subtitle").textContent = dg.topic;
  $("dg-intro").textContent = topic
    ? `5 quick questions about ${dg.topic}. Your course outline is then built for your level — it is fine not to know.`
    : "A few quick questions to find what you already know. Honest answers give a better plan — it is fine not to know.";
  $("dg-eval-text").textContent = building
    ? "Building your course…"
    : topic
      ? "Checking your answers and building your course… this can take up to a minute"
      : "Checking your answers and building your plan… this can take up to a minute";
  const skip = $("btn-dg-skip");
  const back = $("btn-dg-back");
  const idk = $("btn-dg-idk");
  const restart = $("btn-dg-restart");
  restart.classList.toggle("hidden", phase !== "questions");
  const primary = $("btn-dg-primary");
  const busyPhase = phase === "loading" || phase === "evaluating" || building;
  document.querySelector("#form-diagnostic .modal-footer").classList.toggle("hidden", busyPhase);

  const last = dg.questions.length - 1;
  if (uiState === "questions") {
    const q = dg.questions[dg.idx];
    const n = dg.questions.length;
    $("dg-module").textContent = q.module || `Module ${q.module_no}`;
    $("dg-question").innerHTML = renderMarkdown(q.question);
    $("dg-answer").value = dg.answers[dg.idx]?.answer || "";
    $("dg-dots").setAttribute("aria-label", `Question ${dg.idx + 1} of ${n}`);
    renderDgProgress();
  }

  skip.classList.add("hidden");
  back.classList.add("hidden");
  idk.classList.add("hidden");
  const skipLabel = topic ? "Skip — build a beginner course" : "Skip for now";
  if (phase === "intro") {
    skip.textContent = skipLabel;
    skip.classList.remove("hidden");
    primary.textContent = "Start";
  } else if (phase === "questions") {
    back.classList.toggle("hidden", dg.idx === 0);
    idk.classList.remove("hidden");
    primary.textContent = dg.idx === last ? "Finish" : "Next";
  } else if (phase === "results") {
    renderDgResults();
    primary.textContent = "Start learning";
    if (dg.result?.mode !== "topic") {
      skip.textContent = "Close";
      skip.classList.remove("hidden");
    }
  } else if (phase === "error") {
    primary.textContent = "Try again";
    if (dg.errFrom === "start") {
      skip.textContent = skipLabel;
      skip.classList.remove("hidden");
    } else {
      back.classList.remove("hidden");
    }
  }
  if (!focus) return;
  if (phase === "questions") $("dg-answer").focus();
  else if (!busyPhase) primary.focus();
}

function openDiagnostic(slug, topic) {
  if (!slug) return;
  if (dg.busy) {
    if (dg.slug !== slug) return; // a request for another course is pending
  } else if (state.outlineBusy.has(slug)) {
    showToast("This course is being built right now");
    return;
  } else if (dg.slug !== slug || dg.phase !== "questions") {
    resetDiagnostic(slug, topic);
    dg.phase = "loading";
    setDgBusy(true);
    dgLoadDraft(dg.slug, dg.token);
  }
  $("modal-diagnostic").classList.remove("hidden");
  renderDiagnostic(!dg.busy);
}

// Looks for a saved draft; restores it, or falls back to the intro.
async function dgLoadDraft(slug, token) {
  let draft = null;
  try {
    const res = await api(`/api/courses/${encodeURIComponent(slug)}/diagnostic/draft`);
    draft = res.draft || null;
  } catch { /* no draft: show the intro */ }
  if (token !== dg.token) return;
  setDgBusy(false);
  const qs = Array.isArray(draft?.questions) ? draft.questions.filter((q) => q && q.question) : [];
  if (qs.length && qs.length === draft.questions.length) {
    const saved = Array.isArray(draft.answers) ? draft.answers : [];
    dg.mode = draft.mode === "topic" ? "topic" : "modules";
    dg.questions = qs;
    dg.answers = qs.map((_, i) => {
      const a = saved[i];
      const text = typeof a?.answer === "string" ? a.answer : "";
      return { answer: text, skipped: a?.skipped === false ? text.trim() === "" : true };
    });
    const first = dg.answers.findIndex((a) => !dgIsAnswered(a));
    const savedIdx = Math.max(0, Math.min(qs.length - 1, Number(draft.idx) || 0));
    dg.idx = first === -1 ? savedIdx : first;
    dg.phase = "questions";
  } else {
    dg.phase = "intro";
  }
  renderDiagnostic(!$("modal-diagnostic").classList.contains("hidden"));
}

async function dgRestart() {
  if (dg.busy || dg.phase !== "questions") return;
  if (!confirm("Start over? Your saved answers for this check will be discarded.")) return;
  const { slug, token } = dg;
  dgSave.pending = null;
  setDgBusy(true);
  try {
    await api(`/api/courses/${encodeURIComponent(slug)}/diagnostic/draft`, { method: "DELETE" });
  } catch (err) {
    if (token === dg.token) {
      setDgBusy(false);
      showToast(err.message || "Could not start over", true);
    }
    return;
  }
  dgSetProgress(slug, null);
  if (token !== dg.token) return;
  setDgBusy(false);
  dg.token += 1;
  dg.phase = "intro";
  dg.questions = [];
  dg.answers = [];
  dg.idx = 0;
  setDgError("");
  renderDiagnostic();
}

// The outline already exists (409): drop the modal state quietly and show the course as it is.
async function dgOutlineExists(slug) {
  if (dg.slug === slug) {
    dg.token += 1;
    setDgBusy(false);
    dg.phase = "intro";
    dg.questions = [];
    dg.result = null;
  }
  closeModal("modal-diagnostic");
  showToast("This course already has an outline");
  try {
    const course = await api(`/api/courses/${encodeURIComponent(slug)}`);
    if (state.currentCourse?.slug === slug) {
      state.currentCourse = course;
      renderCourseStudio();
      renderSidebarCourses();
    }
  } catch (err) {
    showToast(err.message, true);
  }
  loadDashboard().catch(() => {});
}

async function dgStart() {
  if (dg.busy) return;
  const { slug, token } = dg;
  setDgError("");
  dg.phase = "loading";
  setDgBusy(true);
  renderDiagnostic();
  let res;
  try {
    res = await api(`/api/courses/${encodeURIComponent(slug)}/diagnostic/start`, { method: "POST", body: "{}" });
  } catch (err) {
    if (token !== dg.token) return;
    setDgBusy(false);
    dg.phase = "error";
    dg.errFrom = "start";
    setDgError(err.message || "Could not prepare your questions.");
    renderDiagnostic();
    return;
  }
  if (token !== dg.token) return;
  setDgBusy(false);
  const qs = Array.isArray(res.questions) ? res.questions.filter((q) => q && q.question) : [];
  if (!qs.length) {
    dg.phase = "error";
    dg.errFrom = "start";
    setDgError("No questions came back. Try again.");
    renderDiagnostic();
    return;
  }
  dg.mode = res.mode === "topic" ? "topic" : "modules";
  dg.questions = qs;
  dg.answers = qs.map(() => ({ answer: "", skipped: true }));
  dg.idx = 0;
  dg.phase = "questions";
  dgSetProgress(slug, { answered: 0, total: qs.length, mode: dg.mode });
  renderDiagnostic();
}

function dgNext() {
  if (dg.busy || dg.phase !== "questions") return;
  dgSaveAnswer();
  if (dg.idx < dg.questions.length - 1) {
    dg.idx += 1;
    dgQueueSave();
    renderDiagnostic();
  } else {
    dgQueueSave();
    dgFinish();
  }
}

function dgBack() {
  if (dg.busy) return;
  if (dg.phase === "error" && dg.errFrom === "finish") {
    setDgError("");
    dg.phase = "questions";
    dg.idx = Math.max(0, dg.questions.length - 1);
    renderDiagnostic();
    return;
  }
  if (dg.phase !== "questions" || dg.idx <= 0) return;
  dgSaveAnswer();
  dg.idx -= 1;
  dgQueueSave();
  renderDiagnostic();
}

function dgGoto(i) {
  if (dg.busy || dg.phase !== "questions" || i === dg.idx || !dg.questions[i]) return;
  dgSaveAnswer();
  dg.idx = i;
  dgQueueSave();
  renderDiagnostic();
}

function dgSkipQuestion() {
  if (dg.busy || dg.phase !== "questions") return;
  $("dg-answer").value = "";
  dg.answers[dg.idx] = { answer: "", skipped: true };
  dgNext();
}

async function dgFinish() {
  if (dg.busy) return;
  const { slug, token, mode } = dg;
  setDgError("");
  dg.phase = "evaluating";
  setDgBusy(true);
  renderDiagnostic();
  const answers = dg.questions.map((q, i) => {
    const a = dg.answers[i] || { answer: "", skipped: true };
    return {
      id: q.id,
      module_no: q.module_no,
      ...(q.stage ? { stage: q.stage } : {}),
      question: q.question,
      answer: a.skipped ? "" : a.answer,
      skipped: Boolean(a.skipped),
    };
  });
  // In topic mode this call also builds the outline, so the studio buttons show the busy state meanwhile.
  if (mode === "topic") {
    state.outlineBusy.add(slug);
    if (state.currentCourse?.slug === slug) renderCourseStudio();
  }
  let res;
  try {
    res = await api(`/api/courses/${encodeURIComponent(slug)}/diagnostic/finish`, {
      method: "POST",
      body: JSON.stringify({ answers }),
    });
  } catch (err) {
    state.outlineBusy.delete(slug);
    if (token !== dg.token) return;
    if (err.status === 409 && mode === "topic") {
      dgOutlineExists(slug);
      return;
    }
    if (state.currentCourse?.slug === slug) renderCourseStudio();
    setDgBusy(false);
    dg.phase = "error";
    dg.errFrom = "finish";
    setDgError(err.message || "Could not check your answers.");
    renderDiagnostic();
    return;
  }
  state.outlineBusy.delete(slug);
  dgSave.pending = null;
  // The course changed server-side even if the modal moved on; keep the studio in sync.
  if (state.currentCourse?.slug === slug && res.course) {
    state.currentCourse = res.course;
    state.currentCourse.diag_progress = null;
    renderCourseStudio();
    renderSidebarCourses();
  }
  if (token !== dg.token) return;
  setDgBusy(false);
  res.mode = res.mode === "topic" ? "topic" : "modules";
  dg.mode = res.mode;
  dg.result = res;
  dg.phase = "results";
  expandCourses([slug]);
  renderDiagnostic();
  try {
    await loadDashboard();
  } catch (err) {
    showToast(err.message, true);
  }
}

// Builds the outline without a level check (modal Skip in topic mode).
async function dgBuild() {
  if (dg.busy || dg.mode !== "topic") return;
  const { slug, token } = dg;
  if (state.outlineBusy.has(slug)) return;
  setDgError("");
  dg.phase = "building";
  setDgBusy(true);
  state.outlineBusy.add(slug);
  renderDiagnostic();
  if (state.currentCourse?.slug === slug) renderCourseStudio();
  let res;
  try {
    res = await api(`/api/courses/${encodeURIComponent(slug)}/outline`, {
      method: "POST",
      body: JSON.stringify({ level: "beginner" }),
    });
  } catch (err) {
    state.outlineBusy.delete(slug);
    if (token !== dg.token) return;
    if (err.status === 409) {
      dgOutlineExists(slug);
      return;
    }
    if (state.currentCourse?.slug === slug) renderCourseStudio();
    setDgBusy(false);
    dg.phase = "intro";
    renderDiagnostic();
    setDgError(err.message || "Could not build your course.");
    return;
  }
  state.outlineBusy.delete(slug);
  dgSave.pending = null;
  if (state.currentCourse?.slug === slug && res.course) {
    state.currentCourse = res.course;
    state.currentCourse.diag_progress = null;
    renderCourseStudio();
    renderSidebarCourses();
  }
  if (token !== dg.token) return;
  setDgBusy(false);
  dg.token += 1;
  dg.phase = "intro";
  closeModal("modal-diagnostic");
  showToast("Course outline ready");
  loadDashboard().catch(() => {});
}

// Studio / dashboard "Build without a check": same call, busy state lives on the button.
async function buildOutlineInline(slug) {
  if (!slug || state.outlineBusy.has(slug) || (dg.busy && dg.slug === slug)) return;
  state.outlineBusy.add(slug);
  if (state.currentCourse?.slug === slug) renderCourseStudio();
  try {
    const res = await api(`/api/courses/${encodeURIComponent(slug)}/outline`, {
      method: "POST",
      body: JSON.stringify({ level: "beginner" }),
    });
    state.outlineBusy.delete(slug);
    if (state.currentCourse?.slug === slug && res.course) {
      state.currentCourse = res.course;
      state.currentCourse.diag_progress = null;
    }
    const row = (state.dashboard?.courses || []).find((x) => x.slug === slug);
    if (row) row.diag_progress = null;
    showToast("Course outline ready");
  } catch (err) {
    state.outlineBusy.delete(slug);
    if (err.status === 409) {
      showToast("This course already has an outline");
      try {
        const course = await api(`/api/courses/${encodeURIComponent(slug)}`);
        if (state.currentCourse?.slug === slug) state.currentCourse = course;
      } catch { /* keep the current view */ }
    } else {
      showToast(err.message, true);
    }
  }
  if (state.currentCourse?.slug === slug) {
    renderCourseStudio();
    renderSidebarCourses();
  }
  loadDashboard().catch(() => {});
}

function dgPrimary() {
  if (dg.busy) return;
  if (dg.phase === "intro") dgStart();
  else if (dg.phase === "questions") dgNext();
  else if (dg.phase === "error") {
    if (dg.errFrom === "start") dgStart();
    else dgFinish();
  } else if (dg.phase === "results") {
    const slug = dg.slug;
    const first = dg.result?.mode === "topic" ? "" : dg.result?.created?.[0]?.slug;
    closeModal("modal-diagnostic");
    if (first) openCourse(first);
    else if (dg.result?.mode === "topic" && state.currentCourse?.slug !== slug) openCourse(slug);
  }
}

function dgSkip() {
  if (dg.busy) return;
  if (dg.mode === "topic" && (dg.phase === "intro" || (dg.phase === "error" && dg.errFrom === "start"))) dgBuild();
  else closeModal("modal-diagnostic");
}

function bindDiagnosticEvents() {
  $("form-diagnostic").addEventListener("submit", (e) => {
    e.preventDefault();
    dgPrimary();
  });
  $("btn-dg-skip").addEventListener("click", dgSkip);
  $("btn-dg-back").addEventListener("click", dgBack);
  $("btn-dg-idk").addEventListener("click", dgSkipQuestion);
  $("btn-dg-restart").addEventListener("click", dgRestart);
  $("dg-dots").addEventListener("click", (e) => {
    const b = e.target.closest("[data-dg-goto]");
    if (b) dgGoto(Number(b.dataset.dgGoto));
  });
  $("dg-answer").addEventListener("input", () => {
    dgSaveAnswer();
    if (dg.phase === "questions") renderDgProgress();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !$("modal-diagnostic").classList.contains("hidden")) closeModal("modal-diagnostic");
  });
  window.addEventListener("pagehide", dgSaveOnHide);
  $("dg-answer").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.isComposing) {
      e.preventDefault();
      dgNext();
    }
  });
  $("dg-created").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-dg-open]");
    if (!btn || dg.busy) return;
    const slug = btn.dataset.dgOpen;
    closeModal("modal-diagnostic");
    openCourse(slug);
  });
  $("btn-diagnostic").addEventListener("click", () => {
    const c = state.currentCourse;
    if (c) openDiagnostic(c.slug, c.topic);
  });
}

function closeMobileSidebar() {
  $("sidebar").classList.remove("open");
  $("sidebar-backdrop").classList.add("hidden");
}

// ---------- Event Listeners ----------

function bindEvents() {
  bindSidebarMenu();
  // Sidebar & Header Navigation
  $("nav-dashboard").addEventListener("click", () => {
    showView("dashboard");
    closeMobileSidebar();
  });
  $("nav-settings").addEventListener("click", () => {
    // Inside a course the gear lands on that course's settings (tone, parent, delete).
    openSettingsModal(state.currentCourse ? "course" : "ai");
    closeMobileSidebar();
  });
  $("btn-studio-settings")?.addEventListener("click", () => openSettingsModal("course"));
  $("provider-status-pill").addEventListener("click", () => openSettingsModal("ai"));
  document.querySelectorAll("[data-settings-cat]").forEach((btn) => {
    btn.addEventListener("click", () => setSettingsCategory(btn.dataset.settingsCat));
  });
  $("btn-dash-course").addEventListener("click", () => openCreateModal());
  $("nav-catalog").addEventListener("click", () => openCatalogModal());
  setupCatalogReorder();
  $("sidebar-catalogs").addEventListener("click", (e) => {
    const tg = e.target.closest("[data-sbcat-toggle]");
    if (tg) {
      const id = Number(tg.dataset.sbcatToggle);
      if (state.openCatalogs.has(id)) {
        state.openCatalogs.delete(id);
      } else {
        // Accordion: opening a catalog closes its siblings (and everything inside them).
        const me = state.catalog.catalogs.find((c) => c.id === id);
        for (const sib of state.catalog.catalogs) {
          if (sib.id !== id && (sib.parent_id ?? null) === (me?.parent_id ?? null)) state.openCatalogs.delete(sib.id);
        }
        state.openCatalogs.add(id);
      }
      renderSidebarCatalogs();
      return;
    }
    const ad = e.target.closest("[data-sbcat-add]");
    if (!ad) return;
    const c = (state.catalog?.courses || []).find((x) => x.id === Number(ad.dataset.sbcatAdd));
    if (!c) return;
    const have = (state.dashboard?.courses || []).find((x) => String(x.topic || "").trim().toLowerCase() === c.topic.trim().toLowerCase());
    if (have) openCourse(have.slug);
    else if (!sbAdding.has(c.id)) {
      sbAdding.add(c.id);
      addCatalogCourse(c.id, {}).finally(() => sbAdding.delete(c.id));
    }
  });
  $("catalog-list").addEventListener("click", (e) => {
    const t = (sel) => e.target.closest(sel);
    let el;
    if ((el = t("[data-cc-add]"))) addCatalogCourse(Number(el.dataset.ccAdd), el);
    else if ((el = t("[data-cc-del]"))) deleteCatalogCourse(Number(el.dataset.ccDel), el);
    else if ((el = t("[data-cat-open]"))) openCatalogAt(Number(el.dataset.catOpen));
  });
  $("catalog-crumbs").addEventListener("click", (e) => {
    const el = e.target.closest("[data-cat-open]");
    if (el) openCatalogAt(Number(el.dataset.catOpen));
  });
  $("btn-catalog-del").addEventListener("click", async (e) => {
    const id = state.catalogAt;
    const parent = state.catalog.catalogs.find((c) => c.id === id)?.parent_id ?? 0;
    await deleteCatalogNode(id, e.currentTarget);
    if (!state.catalog.catalogs.some((c) => c.id === id)) openCatalogAt(parent);
  });
  $("btn-catalog-new").addEventListener("click", () => showCatalogForm($("form-catalog").classList.contains("hidden") ? "catalog" : null));
  $("btn-catalog-course-new").addEventListener("click", () =>
    showCatalogForm($("form-catalog-course").classList.contains("hidden") ? "course" : null),
  );
  $("btn-catalog-cancel").addEventListener("click", () => showCatalogForm(null));
  $("btn-cc-cancel").addEventListener("click", () => showCatalogForm(null));
  $("form-catalog").addEventListener("submit", saveCatalog);
  $("form-catalog-course").addEventListener("submit", saveCatalogCourse);
  $("btn-dash-onboard").addEventListener("click", openOnboardingModal);
  $("btn-export-anki").addEventListener("click", downloadAnkiCsv);
  bindDataEvents();
  bindSyncEvents();

  bindDiagnosticEvents();

  // Adaptive Setup stepper
  $("btn-ob-next").addEventListener("click", obNext);
  $("btn-ob-back").addEventListener("click", obBack);
  $("form-onboarding").addEventListener("submit", (e) => {
    e.preventDefault();
    if (state.obStep < OB_LAST) obNext();
    else submitOnboarding();
  });
  $("form-onboarding").addEventListener("keydown", (e) => {
    if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
    if (e.target.closest("button")) return; // let focused buttons activate normally
    e.preventDefault();
    if (state.obStep < OB_LAST) obNext();
    else submitOnboarding();
  });
  $("btn-header-new").addEventListener("click", () => openCreateModal());
  $("btn-back-dash").addEventListener("click", () => showView("dashboard"));

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && state.focusMode && !readingPanelOpen()) {
      setFocusMode(false);
    }
  });

  // Unified Sidebar Toggle (desktop collapse / mobile drawer)
  $("btn-sidebar-toggle")?.addEventListener("click", () => {
    if (window.innerWidth <= 768) {
      const open = $("sidebar").classList.toggle("open");
      $("sidebar-backdrop").classList.toggle("hidden", !open);
    } else {
      const collapsed = document.body.classList.contains("sidebar-collapsed");
      setSidebarCollapsed(!collapsed);
    }
  });
  $("sidebar-backdrop").addEventListener("click", closeMobileSidebar);

  // Studio Draggable Resizer + Min/Max Toggle
  const studioGrid = document.querySelector(".studio-grid");
  const resizer = $("studio-resizer");
  const minMaxBtn = $("btn-inspector-minmax");
  applyInspectorPrefs();

  function toggleInspectorMinMax() {
    if (!studioGrid) return;
    const minimized = studioGrid.classList.toggle("inspector-minimized");
    prefs.set("inspector_min", minimized);
  }

  minMaxBtn?.addEventListener("click", (e) => {
    e.stopPropagation();
    toggleInspectorMinMax();
  });
  resizer?.addEventListener("dblclick", toggleInspectorMinMax);
  resizer?.addEventListener("pointerdown", (e) => {
    if (e.target.closest("#btn-inspector-minmax") || !studioGrid) return;
    e.preventDefault();
    studioGrid.classList.remove("inspector-minimized");
    studioGrid.classList.add("is-dragging");
    prefs.set("inspector_min", false);
    resizer.classList.add("dragging");
    resizer.setPointerCapture?.(e.pointerId);

    const onMove = (ev) => {
      const rect = studioGrid.getBoundingClientRect();
      const raw = rect.right - ev.clientX;
      const clamped = Math.max(260, Math.min(620, Math.round(raw)));
      studioGrid.style.setProperty("--inspector-width", `${clamped}px`);
      prefs.set("inspector_width", clamped); // debounced: one POST after the drag settles
    };
    const onUp = () => {
      resizer.classList.remove("dragging");
      studioGrid.classList.remove("is-dragging");
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  });

  // Pomodoro controls
  document.querySelectorAll("[data-pomo-mode]").forEach((btn) => {
    btn.addEventListener("click", () => {
      setPomodoroMode(btn.dataset.pomoMode, Number(btn.dataset.pomoMin) || 25);
    });
  });
  $("btn-pomo-toggle")?.addEventListener("click", togglePomodoro);
  $("btn-pomo-reset")?.addEventListener("click", resetPomodoro);
  $("btn-studio-pomo")?.addEventListener("click", togglePomodoro);
  $("btn-studio-pomo-reset")?.addEventListener("click", resetPomodoro);

  // Habit Tracker form
  $("habit-form")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const input = $("habit-title-input");
    const title = input.value.trim();
    if (!title) return;
    try {
      const res = await api("/api/habits", {
        method: "POST",
        body: JSON.stringify({ title }),
      });
      input.value = "";
      renderHabits(res.habits);
      showToast(`Habit "${title}" added`);
    } catch (err) {
      showToast(err.message, true);
    }
  });

  // Remove saved API keys
  document.querySelectorAll("[data-clear-key]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const which = btn.dataset.clearKey;
      const name = which === "gemini" ? "Gemini" : "Anthropic";
      if (!confirm(`Remove the saved ${name} API key?`)) return;
      btn.disabled = true;
      try {
        state.providers = await api("/api/settings", {
          method: "POST",
          body: JSON.stringify({ [`clear_${which}_api_key`]: true }),
        });
        renderSettingsModal();
        renderProviderStatus();
        showToast(`Saved ${name} key removed`);
      } catch (err) {
        showToast(err.message, true);
      } finally {
        btn.disabled = false;
      }
    });
  });

  // Recompute timers when the tab becomes visible again
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
      tickPomodoro();
    }
  });

  bindCourseEdit();

  // Close Modals
  document.querySelectorAll("[data-close]").forEach((btn) => {
    btn.addEventListener("click", () => closeModal(btn.dataset.close));
  });
  document.querySelectorAll(".modal-overlay").forEach((ov) => {
    ov.addEventListener("click", (e) => {
      if (e.target === ov && ov.dataset.busy !== "1") closeModal(ov.id);
    });
  });

  // Delegated course card / sidebar course / habit clicks
  document.body.addEventListener("click", async (e) => {
    const toggleCourseBtn = e.target.closest("[data-toggle-course]");
    if (toggleCourseBtn) {
      const slug = toggleCourseBtn.dataset.toggleCourse;
      if (state.collapsedCourses.has(slug)) state.collapsedCourses.delete(slug);
      else state.collapsedCourses.add(slug);
      saveCollapsedCourses();
      renderSidebarCourses();
      const again = Array.from(document.querySelectorAll("[data-toggle-course]")).find((b) => b.dataset.toggleCourse === slug);
      again?.focus();
      return;
    }
    const addChildBtn = e.target.closest("[data-add-child]");
    if (addChildBtn) {
      e.stopPropagation();
      closeMobileSidebar();
      openCreateModal(addChildBtn.dataset.addChild);
      return;
    }
    const editBtn = e.target.closest("[data-edit-msg]");
    if (editBtn) {
      e.stopPropagation();
      openMessageEditor(Number(editBtn.dataset.editMsg));
      return;
    }
    if (e.target.closest("[data-edit-cancel]")) {
      e.stopPropagation();
      closeMessageEditor();
      return;
    }
    if (e.target.closest("[data-edit-save]")) {
      e.stopPropagation();
      saveEditedMessage();
      return;
    }
    const undoBtn = e.target.closest("[data-undo-grade]");
    if (undoBtn) {
      e.stopPropagation();
      undoBtn.disabled = true;
      undoGrade(Number(undoBtn.dataset.undoGrade));
      return;
    }
    const checkBtn = e.target.closest("[data-check-level]");
    if (checkBtn) {
      e.stopPropagation();
      const slug = checkBtn.dataset.checkLevel;
      if (state.currentCourse?.slug !== slug) await openCourse(slug);
      const cur = state.currentCourse;
      if (cur?.slug === slug) openDiagnostic(slug, cur.topic);
      return;
    }
    const buildBtn = e.target.closest("[data-build-outline]");
    if (buildBtn) {
      e.stopPropagation();
      buildOutlineInline(buildBtn.dataset.buildOutline);
      return;
    }
    const toggleHabitBtn = e.target.closest("[data-toggle-habit]");
    if (toggleHabitBtn) {
      try {
        const res = await api(`/api/habits/${toggleHabitBtn.dataset.toggleHabit}/toggle`, { method: "POST" });
        renderHabits(res.habits);
        loadActivity();
      } catch (err) {
        showToast(err.message, true);
      }
      return;
    }
    const delHabitBtn = e.target.closest("[data-delete-habit]");
    if (delHabitBtn) {
      if (!confirm("Delete this habit and all its history?")) return;
      try {
        const res = await api(`/api/habits/${delHabitBtn.dataset.deleteHabit}`, { method: "DELETE" });
        renderHabits(res.habits);
        showToast("Habit removed");
      } catch (err) {
        showToast(err.message, true);
      }
      return;
    }
    const openBtn = e.target.closest("[data-open-course]");
    if (openBtn) {
      e.stopPropagation();
      openCourse(openBtn.dataset.openCourse);
      return;
    }
    const viewBtn = e.target.closest("[data-chat-view]");
    if (viewBtn && state.currentCourse) {
      setChatView(viewBtn.dataset.chatView, { focus: Boolean(viewBtn.closest("#chat-thread-head")) });
      return;
    }
    const clearBtn = e.target.closest("[data-clear-thread]");
    if (clearBtn && state.currentCourse) {
      clearChatThread(clearBtn.dataset.clearThread);
      return;
    }
    const focusBtn = e.target.closest("[data-focus-unit]");
    if (focusBtn && state.currentCourse) {
      focusUnit(focusBtn.dataset.focusUnit);
      return;
    }
    const splitBtn = e.target.closest("[data-split-module]");
    if (splitBtn && state.currentCourse) {
      splitModule(state.currentCourse.slug, Number(splitBtn.dataset.splitModule), { focus: false });
    }
  });

  // Inspector Tabs
  document.querySelectorAll(".inspector-panel .tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      const target = tab.dataset.tab;
      document.querySelectorAll(".inspector-panel .tab").forEach((t) => {
        t.classList.toggle("active", t === tab);
        t.setAttribute("aria-selected", t === tab ? "true" : "false");
      });
      document.querySelectorAll(".inspector-panel .tab-content").forEach((panel) => {
        panel.classList.toggle("active", panel.id === `tab-${target}`);
      });
      if (target === "map") {
        state.mapDot = false;
        syncMapDot();
        applyMapFlash();
      }
    });
  });

  // Thread view tabs: arrow keys move between "This unit" and "All".
  document.addEventListener("keydown", (e) => {
    const tab = e.target.closest?.("#chat-thread-head [role=tab]");
    if (!tab || !["ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key)) return;
    e.preventDefault();
    const next = e.key === "ArrowRight" || e.key === "End" ? "all" : "unit";
    setChatView(next, { focus: true });
  });

  // Editing one of your own messages: keep the text in state (the list is redrawn often), Esc cancels,
  // Ctrl/Cmd+Enter sends. Handled on the list itself so global shortcuts never see these keys.
  const chatList = $("chat-messages");
  chatList.addEventListener("input", (e) => {
    if (!e.target.classList?.contains("msg-edit-input") || !state.editMsg) return;
    state.editMsg.text = e.target.value;
    e.target.style.height = "auto";
    e.target.style.height = `${Math.min(e.target.scrollHeight + 2, 320)}px`;
  });
  chatList.addEventListener("keydown", (e) => {
    if (!e.target.classList?.contains("msg-edit-input")) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeMessageEditor();
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      e.stopPropagation();
      saveEditedMessage();
    }
  });

  // Quick Prompt Chips
  document.querySelectorAll(".quick-prompts .chip").forEach((chip) => {
    chip.addEventListener("click", () => sendChatMessage(chip.dataset.prompt));
  });

  // Chat Form
  $("chat-form").addEventListener("submit", (e) => {
    e.preventDefault();
    const input = $("chat-input");
    const txt = input.value;
    if (!txt.trim()) return;
    const slug = state.currentCourse?.slug;
    input.value = "";
    if (state.currentCourse) state.chatDrafts.delete(chatDraftKey(state.currentCourse));
    sendChatMessage(txt).then((ok) => {
      // Rejected before sending (busy or locked): put the text back, but only in its own course.
      if (!ok && state.currentCourse?.slug === slug && !state.chatPending.has(slug) && !input.value) input.value = txt;
    });
  });

  $("chat-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      $("chat-form").requestSubmit();
    }
  });

  // Tone & Mastery Goal Change (inside Settings -> Course)
  $("course-parent-select")?.addEventListener("change", async (e) => {
    const c = state.currentCourse;
    if (!c) return;
    const sel = e.target;
    const prev = c.parent_slug || "";
    const next = sel.value;
    if (next === prev) return;
    sel.disabled = true;
    try {
      const updated = await api(`/api/courses/${encodeURIComponent(c.slug)}`, {
        method: "PATCH",
        body: JSON.stringify({ parent: next }),
      });
      state.currentCourse = updated;
      if (next) expandCourses([next]);
      renderCourseStudio();
      await loadDashboard();
      renderSettingsParentSelect();
      const parentTopic = state.dashboard?.courses?.find((x) => x.slug === next)?.topic || next;
      showToast(next ? `Moved under “${parentTopic}”` : "Moved to top level");
    } catch (err) {
      sel.value = prev;
      showToast(err.message, true);
    } finally {
      sel.disabled = false;
    }
  });


  // Card keyboard activation (cards are role="button" articles)
  document.body.addEventListener("keydown", (e) => {
    if (e.target.classList?.contains("course-card") && (e.key === "Enter" || e.key === " ")) {
      e.preventDefault();
      openCourse(e.target.dataset.openCourse);
    }
  });

  $("course-tone-select")?.addEventListener("change", async (e) => {
    if (!state.currentCourse) return;
    try {
      state.currentCourse = await api(`/api/courses/${encodeURIComponent(state.currentCourse.slug)}`, {
        method: "PATCH",
        body: JSON.stringify({ tone: e.target.value }),
      });
      showToast(`Tone set to ${e.target.value}`);
    } catch (err) {
      showToast(err.message, true);
    }
  });

  $("course-target-select")?.addEventListener("change", async (e) => {
    if (!state.currentCourse) return;
    try {
      state.currentCourse = await api(`/api/courses/${encodeURIComponent(state.currentCourse.slug)}`, {
        method: "PATCH",
        body: JSON.stringify({ target: Number(e.target.value) }),
      });
      renderCourseStudio();
      loadDashboard();
      showToast(`Mastery Goal updated to ${e.target.value}%`);
    } catch (err) {
      showToast(err.message, true);
    }
  });

  $("course-minutes-select")?.addEventListener("change", async (e) => {
    if (!state.currentCourse) return;
    try {
      state.currentCourse = await api(`/api/courses/${encodeURIComponent(state.currentCourse.slug)}`, {
        method: "PATCH",
        body: JSON.stringify({ minutes: Number(e.target.value) }),
      });
      applyCourseDuration(state.currentCourse);
      showToast(`Session length set to ${e.target.value} min`);
    } catch (err) {
      showToast(err.message, true);
    }
  });

  // Delete Course (inside Settings -> Course)
  $("btn-delete-course")?.addEventListener("click", async () => {
    if (!state.currentCourse) return;
    const cc = state.currentCourse;
    const hasKids = (cc.child_count ?? (cc.children || []).length) > 0;
    const keepNote = hasKids ? "\n\nIts sub-courses are kept and will move to the top level." : "";
    if (!confirm(`Delete course "${cc.topic}" from SQLite?${keepNote}`)) return;
    try {
      await api(`/api/courses/${encodeURIComponent(state.currentCourse.slug)}`, { method: "DELETE" });
      closeModal("modal-settings");
      showToast("Course deleted");
      showView("dashboard");
    } catch (err) {
      showToast(err.message, true);
    }
  });

  // Term Form
  $("term-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!state.currentCourse) return;
    const term = $("term-input").value.trim();
    const meaning = $("term-meaning").value.trim();
    if (!term || !meaning) return;
    try {
      state.currentCourse = await api(`/api/courses/${encodeURIComponent(state.currentCourse.slug)}/terms`, {
        method: "POST",
        body: JSON.stringify({ term, meaning }),
      });
      $("term-input").value = "";
      $("term-meaning").value = "";
      renderTerms();
      loadDashboard();
      showToast(`Saved term "${term}"`);
    } catch (err) {
      showToast(err.message, true);
    }
  });

  // New Single Course Form
  $("form-new-course").addEventListener("submit", async (e) => {
    e.preventDefault();
    const btn = $("btn-submit-course");
    if (btn.disabled) return; // double submit (Enter + click)
    btn.disabled = true;
    try {
      const parentSlug = $("nc-parent")?.value || "";
      const res = await api("/api/courses", {
        method: "POST",
        body: JSON.stringify({
          ...(parentSlug ? { parent: parentSlug } : {}),
          topic: $("nc-topic").value.trim(),
          goal: $("nc-goal").value.trim(),
          auto_generate: false,
        }),
      });
      closeModal("modal-create");
      $("form-new-course").reset();
      if (parentSlug) expandCourses([parentSlug]);
      try {
        await loadDashboard();
      } catch (err) {
        showToast(err.message, true);
      }
      showToast(`Course "${res.course.topic}" created`);
      await openCourse(res.course.slug);
      if (state.currentCourse?.slug === res.course.slug) openDiagnostic(res.course.slug, res.course.topic);
    } catch (err) {
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
    }
  });

  // Provider -> Model dropdown sync
  $("set-provider").addEventListener("change", (e) => {
    populateModelSelect($("set-model-select"), e.target.value);
    refreshInheritedRoleModels();
  });
  $("set-model-select").addEventListener("change", refreshInheritedRoleModels);
  document.querySelectorAll("[data-role-provider]").forEach((sel) => {
    sel.addEventListener("change", (e) => {
      populateModelSelect($(`set-${sel.dataset.roleProvider}-model`), e.target.value);
    });
  });
  // Settings Form
  $("form-settings").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const prov = $("set-provider").value;
      const chosenModel = $("set-model-select").value;
      const payload = { active_provider: prov };
      if (prov === "gemini") payload.gemini_model = chosenModel;
      if (prov === "claude-cli") payload.claude_cli_model = chosenModel;
      if (prov === "claude-api") payload.claude_model = chosenModel;

      payload.roles = {};
      for (const role of ["learn", "plan"]) {
        payload.roles[role] = {
          provider: $(`set-${role}-provider`).value,
          model: $(`set-${role}-model`).value,
        };
      }

      const gKey = $("set-gemini-key").value.trim();
      const aKey = $("set-anthropic-key").value.trim();
      if (gKey) payload.gemini_api_key = gKey;
      if (aKey) payload.anthropic_api_key = aKey;

      state.providers = await api("/api/settings", {
        method: "POST",
        body: JSON.stringify(payload),
      });
      renderProviderStatus();
      closeModal("modal-settings");
      showToast("AI provider & model saved to SQLite");
    } catch (err) {
      showToast(err.message, true);
    }
  });
}

// ---------- Boot ----------

async function init() {
  const applyAllPrefs = () =>
    prefs.quietly(() => {
      applyTheme(prefs.get("theme", "violet"));
      loadReadingPrefs();
      setSidebarCollapsed(prefs.get("sidebar_collapsed", false) === true);
      setBionicMode(prefs.get("bionic", false) === true);
      setFocusMode(prefs.get("focus", false) === true);
      applyInspectorPrefs();
      state.collapsedCourses = loadCollapsedCourses();
    });
  reapplyAllPrefs = applyAllPrefs;
  initReadingPanel();
  applyAllPrefs(); // from the localStorage cache
  bindEvents();
  // Server (SQLite) wins when it has values; failure keeps the cache.
  if (await prefs.load()) applyAllPrefs();
  try {
    await Promise.all([loadProviders(), loadDashboard(), loadCatalog()]);
  } catch (err) {
    showToast(`Failed to connect to server: ${err.message}`, true);
  }
}

init();
