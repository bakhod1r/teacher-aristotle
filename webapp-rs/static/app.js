// Teacher Aristotle — Mastery Learning Studio Frontend

const state = {
  dashboard: null,
  providers: null,
  currentCourse: null,
  collapsedCourses: loadCollapsedCourses(),
  sendingChat: false,
  bionicMode: false,
  focusMode: false,
  timerSeconds: 45 * 60,
  timerRunning: false,
  timerInterval: null,
  timerEndAt: 0,
  timerWarned: false,
  pomoMode: "focus",
  pomoDurationMin: 25,
  pomoSeconds: 25 * 60,
  pomoRunning: false,
  pomoInterval: null,
  pomoEndAt: 0,
  obStep: 1,
  obBusy: false,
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

function renderMarkdown(raw) {
  const escaped = escapeHtml(raw || "");
  // Code blocks
  let html = escaped.replace(/```([\s\S]*?)```/g, (_, code) => {
    const cleaned = code.replace(/^[a-zA-Z0-9_-]+\n/, "");
    return `<pre><code>${cleaned}</code></pre>`;
  });
  // Inline code
  html = html.replace(/`([^`\n]+)`/g, "<code>$1</code>");
  // Bold
  html = html.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  // Headings
  html = html.replace(/^### (.+)$/gm, "<h3>$1</h3>");
  html = html.replace(/^## (.+)$/gm, "<h2>$1</h2>");
  html = html.replace(/^# (.+)$/gm, "<h2>$1</h2>");
  // Paragraphs & line breaks
  const parts = html.split(/\n{2,}/).map((block) => {
    const trimmed = block.trim();
    if (!trimmed) return "";
    if (trimmed.startsWith("<h2>") || trimmed.startsWith("<h3>") || trimmed.startsWith("<pre>")) {
      return trimmed;
    }
    return `<p>${trimmed.replace(/\n/g, "<br/>")}</p>`;
  });
  return applyBionicToHtml(parts.join(""));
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
    throw new Error(data.error || `Request failed (${res.status})`);
  }
  return data;
}

const VALID_THEMES = ["violet", "midnight", "parchment", "forest"];

function applyTheme(theme) {
  const chosen = VALID_THEMES.includes(theme) ? theme : "violet";
  if (chosen === "violet") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", chosen);
  }
  localStorage.setItem("aristotle_theme", chosen);
  document.querySelectorAll("[data-theme-pick]").forEach((btn) => {
    const isActive = btn.dataset.themePick === chosen;
    btn.classList.toggle("active", isActive);
    btn.setAttribute("aria-pressed", isActive ? "true" : "false");
  });
}

function setBionicMode(enabled) {
  state.bionicMode = Boolean(enabled);
  document.body.classList.toggle("bionic-mode", state.bionicMode);
  localStorage.setItem("aristotle_bionic", state.bionicMode ? "1" : "0");
  const btn = $("btn-bionic-toggle");
  if (btn) {
    btn.classList.toggle("active", state.bionicMode);
    btn.setAttribute("aria-checked", state.bionicMode ? "true" : "false");
  }
  if (state.currentCourse) renderChatMessages();
}

function setFocusMode(enabled) {
  state.focusMode = Boolean(enabled);
  document.body.classList.toggle("focus-mode", state.focusMode);
  localStorage.setItem("aristotle_focus", state.focusMode ? "1" : "0");
  const btn = $("btn-focus-toggle");
  if (btn) {
    btn.classList.toggle("active", state.focusMode);
    btn.setAttribute("aria-pressed", state.focusMode ? "true" : "false");
    const label = btn.querySelector("span");
    if (label) label.textContent = state.focusMode ? "Exit Focus" : "Focus";
  }
  const sw = $("btn-focus-switch");
  if (sw) {
    sw.classList.toggle("active", state.focusMode);
    sw.setAttribute("aria-checked", state.focusMode ? "true" : "false");
  }
}

function setSidebarCollapsed(collapsed) {
  const isCollapsed = Boolean(collapsed);
  document.body.classList.toggle("sidebar-collapsed", isCollapsed);
  localStorage.setItem("aristotle_sidebar_collapsed", isCollapsed ? "1" : "0");
}

// ---------- Data Loading ----------

async function loadProviders() {
  state.providers = await api("/api/providers");
  renderProviderStatus();
}

async function loadDashboard() {
  state.dashboard = await api("/api/dashboard");
  renderSidebarCourses();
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
  try {
    const course = await api(`/api/courses/${encodeURIComponent(slug)}`);
    state.currentCourse = course;
    expandCourses(ancestorSlugs(course));
    resetTimer((course.minutes || 45) * 60);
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
  try {
    const raw = JSON.parse(localStorage.getItem("aristotle_collapsed_courses") || "[]");
    return new Set(Array.isArray(raw) ? raw.filter((s) => typeof s === "string") : []);
  } catch {
    return new Set();
  }
}

function saveCollapsedCourses() {
  try {
    localStorage.setItem("aristotle_collapsed_courses", JSON.stringify(Array.from(state.collapsedCourses)));
  } catch {}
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

function renderSidebarCourses() {
  const courses = state.dashboard?.courses || [];
  $("sidebar-course-count").textContent = String(courses.length);
  const activeSlug = state.currentCourse?.slug;

  if (!courses.length) {
    $("sidebar-courses").innerHTML = `<div style="padding: 8px; font-size: 12.5px; color: var(--color-muted-foreground);">No courses yet. Click + New Course.</div>`;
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
    const toggle = kids.length
      ? `<button class="sb-toggle ${open ? "open" : ""}" type="button" data-toggle-course="${escapeHtml(c.slug)}" aria-expanded="${open ? "true" : "false"}" aria-label="${open ? "Collapse" : "Expand"} ${name}">
           <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 6 15 12 9 18"></polyline></svg>
         </button>`
      : `<span class="sb-toggle-spacer" aria-hidden="true"></span>`;
    const childrenHtml = kids.length && open ? `<div class="sb-kids">${kids.map(renderNode).join("")}</div>` : "";
    return `
      <div class="sb-node">
        <div class="sb-row">
          ${toggle}
          <button class="sidebar-course-item ${c.slug === activeSlug ? "active" : ""}" type="button" data-open-course="${escapeHtml(c.slug)}" title="${name}">
            <div class="sidebar-course-top">
              <span class="sidebar-course-name">${name}</span>
              <span class="sidebar-course-pct">${pct}%</span>
            </div>
            <div class="sidebar-course-bar" aria-hidden="true">
              <span style="width:${pct}%"></span>
            </div>
          </button>
          <button class="sb-add" type="button" data-add-child="${escapeHtml(c.slug)}" title="Add sub-course under ${name}" aria-label="Add sub-course under ${name}">
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" aria-hidden="true">
              <line x1="12" y1="5" x2="12" y2="19"></line>
              <line x1="5" y1="12" x2="19" y2="12"></line>
            </svg>
          </button>
        </div>
        ${childrenHtml}
      </div>`;
  };
  $("sidebar-courses").innerHTML = tree.roots.map(renderNode).join("");
}

function renderDashboard() {
  const d = state.dashboard;
  if (!d) return;
  const { stats, goals, courses } = d;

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

  // Goals Section
  const goalsSec = $("goals-section");
  if (goals && goals.length) {
    goalsSec.classList.remove("hidden");
    $("goals-grid").innerHTML = goals
      .map(
        (g) => `
        <div class="goal-card">
          <div class="goal-card-top">
            <div>
              <div class="goal-title">${escapeHtml(g.title)}</div>
              <div class="badge badge-violet" style="margin-top:4px;">${g.course_count} course${g.course_count === 1 ? "" : "s"}</div>
            </div>
            <div class="course-big-pct">${g.progress}%</div>
          </div>
          ${g.description ? `<p class="goal-desc">${escapeHtml(g.description)}</p>` : ""}
          <div class="progress-track">
            <div class="progress-fill" style="width:${g.progress}%"></div>
          </div>
        </div>`
      )
      .join("");
  } else {
    goalsSec.classList.add("hidden");
  }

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
    $("btn-empty-new")?.addEventListener("click", () => openCreateModal("course"));
    return;
  }

  const tree = buildCourseTree(courses);

  const renderCourseCard = (c, idx, tree) => {
    const kids = tree.kids.get(c.slug) || [];
    const isContainer = Boolean(c.is_container);
    const hasKids = kids.length > 0;
    const bigPct = hasKids ? rollupOf(c) : c.overall;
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

    const modsHtml = isContainer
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
              ${c.due_count ? `<span class="badge badge-cyan">${c.due_count} due</span>` : ""}
              ${c.open_gap_count ? `<span class="badge badge-danger">${c.open_gap_count} gap${c.open_gap_count > 1 ? "s" : ""}</span>` : ""}
            </div>
            <h3 class="course-card-title">${escapeHtml(c.topic)}</h3>
            ${c.goal ? `<p class="course-card-goal">${escapeHtml(c.goal)}</p>` : ""}
          </div>
          <div class="course-big-pct">${bigPct}%</div>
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

        ${modsHtml ? `<div class="module-mini-list">${modsHtml}</div>` : ""}
        ${subHtml}

        <div class="course-card-footer">
          <span class="section-hint">${isContainer ? "Groups sub-courses" : `${c.total_units} unit${c.total_units === 1 ? "" : "s"} &middot; ${(c.terms || []).length} terms`}</span>
          <span class="badge badge-violet">Continue &rarr;</span>
        </div>
      </article>`;
  };

  $("courses-grid").innerHTML = `<div class="courses-grid">${tree.roots.map((c, i) => renderCourseCard(c, i, tree)).join("")}</div>`;
}

// ---------- Render: Course Studio ----------

function renderCourseStudio() {
  const c = state.currentCourse;
  if (!c) return;

  $("course-title").textContent = c.topic;
  const headPct = (c.children || []).length ? rollupOf(c) : c.overall;
  $("course-pct-badge").textContent = `${headPct}%`;
  renderBreadcrumb(c);
  $("header-context-title").textContent = c.topic;
  $("header-context-badge").textContent = `${headPct}%`;
  $("header-context-badge").classList.remove("hidden");
  $("course-level-badge").textContent = `L${c.level} ${c.level_label}`;
  $("course-level-badge").classList.toggle("hidden", Boolean(c.is_container));
  const subCount = (c.children || []).length;
  $("course-meta").textContent = c.is_container
    ? `${subCount} sub-course${subCount === 1 ? "" : "s"} · progress is the average of everything inside`
    : `Target ${c.target}% · Focus: ${c.focus_unit || "Not set"}${c.goal ? " · " + c.goal : ""}`;
  $("course-tone-select").value = c.tone || "balanced";
  $("btn-diagnostic").classList.toggle("hidden", Boolean(c.is_container) || !(c.modules || []).length);
  $("score-focus-label").textContent = c.focus_unit || "select a unit in Skill Map";

  renderChatMessages();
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

function renderChatMessages() {
  const c = state.currentCourse;
  const container = $("chat-messages");
  const msgs = c.messages || [];

  if (!msgs.length && c.is_container) {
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

  if (!msgs.length) {
    container.innerHTML = `
      <div class="msg msg-assistant">
        <div class="msg-meta"><span>Teacher Aristotle</span><span>Ready</span></div>
        <div class="msg-body">
          <h2>Welcome to ${escapeHtml(c.topic)}</h2>
          <p>Current mastery is <strong>${(c.children || []).length ? rollupOf(c) : c.overall}%</strong> (target ${c.target}%). Focus unit: <code>${escapeHtml(c.focus_unit || "Module 1")}</code>.</p>
          <p>Click <strong>Continue Unit</strong> below or type your first message to begin. Tutor model: <strong>${escapeHtml(describeRole("learn") || "not configured")}</strong>.</p>
        </div>
      </div>`;
    return;
  }

  container.innerHTML = msgs
    .map((m) => {
      if (m.role === "user") {
        return `<div class="msg msg-user">${escapeHtml(m.content).replace(/\n/g, "<br/>")}</div>`;
      }
      let metaObj = {};
      try {
        metaObj = JSON.parse(m.meta_json || "{}");
      } catch {}
      const scoreBadge = metaObj.score
        ? `<div class="score-pill ${metaObj.score.delta < 0 ? "neg" : ""}">
             ${escapeHtml(metaObj.score.unit)}: ${metaObj.score.before}% &rarr; ${metaObj.score.after}%
             ${metaObj.score.notes?.length ? ` (${escapeHtml(metaObj.score.notes.join("; "))})` : ""}
           </div>`
        : "";
      const provLabel = m.provider ? `${m.provider}${m.model ? " · " + m.model : ""}` : "Teacher Aristotle";
      return `
        <div class="msg msg-assistant">
          <div class="msg-meta"><span>Teacher Aristotle</span><span>${escapeHtml(provLabel)}</span></div>
          <div class="msg-body">${renderMarkdown(m.content)}</div>
          ${scoreBadge}
        </div>`;
    })
    .join("");

  if (state.sendingChat) {
    container.innerHTML += `
      <div class="typing-indicator" aria-label="Tutor is thinking">
        <span class="typing-dot"></span>
        <span class="typing-dot"></span>
        <span class="typing-dot"></span>
      </div>`;
  }
  container.scrollTop = container.scrollHeight;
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
  if (!c.modules?.length) {
    el.innerHTML =
      subHtml +
      `<p class="helper-text">${children.length || c.is_container ? "This course groups its sub-courses. Open one to start learning." : "No modules in this course yet."}</p>`;
    return;
  }

  el.innerHTML = subHtml + c.modules
    .map((m) => {
      const mScore = m.score === null ? "Not tested" : `${m.score}%`;
      const unitsHtml = m.units.length
        ? m.units
            .map((u) => {
              const isFocus = u.unit_code === c.focus_unit;
              const tags = [];
              if (isFocus) tags.push(`<span class="badge badge-violet">Current</span>`);
              if (u.open_gaps) tags.push(`<span class="badge badge-danger">${u.open_gaps} gap</span>`);
              if (u.held) tags.push(`<span class="badge badge-warn">${escapeHtml(u.held)}</span>`);
              if (u.due_date) tags.push(`<span class="badge ${u.is_due ? "badge-cyan" : "badge-muted"}">due ${escapeHtml(u.due_date.slice(5))}</span>`);
              return `
                <button class="unit-row ${isFocus ? "focus" : ""}" type="button" data-focus-unit="${escapeHtml(u.unit_code)}">
                  <div class="unit-info">
                    <span class="unit-name">${escapeHtml(u.unit_code)} ${escapeHtml(u.name)}</span>
                    ${tags.length ? `<div class="unit-tags">${tags.join("")}</div>` : ""}
                  </div>
                  <span class="unit-score">${u.score}%</span>
                </button>`;
            })
            .join("")
        : `<button class="btn btn-secondary btn-sm btn-full" type="button" data-split-module="${m.no}">Split Module into Units</button>`;

      return `
        <div class="mod-block">
          <div class="mod-head">
            <span class="mod-title">${m.no}. ${escapeHtml(m.name)}</span>
            <span class="badge badge-muted">${mScore}</span>
          </div>
          ${unitsHtml}
        </div>`;
    })
    .join("");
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

function updatePomodoroDisplay() {
  const total = state.pomoDurationMin * 60;
  const circ = 2 * Math.PI * 52;
  const ratio = total > 0 ? state.pomoSeconds / total : 0;
  $("pomo-display").textContent = formatClock(state.pomoSeconds);
  $("pomo-ring-fill").style.strokeDashoffset = String(circ * (1 - ratio));
  const labels = { sprint: "Quick Sprint", focus: "Pomodoro", deep: "Deep Work" };
  $("pomo-mode-label").textContent = labels[state.pomoMode] || "Focus";
}

function setPomodoroMode(mode, minutes) {
  clearInterval(state.pomoInterval);
  state.pomoRunning = false;
  state.pomoMode = mode;
  state.pomoDurationMin = minutes;
  state.pomoSeconds = minutes * 60;
  $("btn-pomo-toggle").textContent = "Start Focus";
  document.querySelectorAll("[data-pomo-mode]").forEach((b) => {
    b.classList.toggle("active", b.dataset.pomoMode === mode);
  });
  updatePomodoroDisplay();
}

async function completePomodoroSession() {
  try {
    const res = await api("/api/pomodoro/complete", {
      method: "POST",
      body: JSON.stringify({
        mode: state.pomoMode,
        duration_minutes: state.pomoDurationMin,
        course_slug: state.currentCourse?.slug || "",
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
  updatePomodoroDisplay();
  if (remaining === 0) {
    clearInterval(state.pomoInterval);
    state.pomoRunning = false;
    $("btn-pomo-toggle").textContent = "Start Focus";
    completePomodoroSession();
  }
}

function togglePomodoro() {
  if (state.pomoRunning) {
    tickPomodoro();
    if (!state.pomoRunning) return; // finished just now
    clearInterval(state.pomoInterval);
    state.pomoRunning = false;
    $("btn-pomo-toggle").textContent = "Resume";
  } else {
    if (state.pomoSeconds <= 0) state.pomoSeconds = state.pomoDurationMin * 60;
    state.pomoRunning = true;
    state.pomoEndAt = Date.now() + state.pomoSeconds * 1000;
    $("btn-pomo-toggle").textContent = "Pause";
    clearInterval(state.pomoInterval);
    state.pomoInterval = setInterval(tickPomodoro, 500);
    updatePomodoroDisplay();
  }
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

// ---------- Timer ----------

function formatClock(sec) {
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

function resetTimer(seconds) {
  clearInterval(state.timerInterval);
  state.timerRunning = false;
  state.timerSeconds = seconds;
  $("timer-display").textContent = formatClock(seconds);
  $("btn-timer-toggle").textContent = "Start";
}

function tickTimer() {
  if (!state.timerRunning) return;
  const remaining = Math.max(0, Math.ceil((state.timerEndAt - Date.now()) / 1000));
  state.timerSeconds = remaining;
  $("timer-display").textContent = formatClock(remaining);
  if (remaining === 0) {
    clearInterval(state.timerInterval);
    state.timerRunning = false;
    $("btn-timer-toggle").textContent = "Start";
    showToast("Session time is up! Great work today.");
  } else if (remaining <= 300 && !state.timerWarned) {
    state.timerWarned = true;
    showToast("5 minutes left in your session!");
  }
}

function toggleTimer() {
  if (state.timerRunning) {
    tickTimer();
    if (!state.timerRunning) return; // finished just now
    clearInterval(state.timerInterval);
    state.timerRunning = false;
    $("btn-timer-toggle").textContent = "Resume";
  } else {
    if (state.timerSeconds <= 0) state.timerSeconds = (state.currentCourse?.minutes || 45) * 60;
    state.timerRunning = true;
    state.timerEndAt = Date.now() + state.timerSeconds * 1000;
    // Already inside the last 5 minutes: do not warn again.
    state.timerWarned = state.timerSeconds <= 300;
    $("btn-timer-toggle").textContent = "Pause";
    clearInterval(state.timerInterval);
    state.timerInterval = setInterval(tickTimer, 500);
    $("timer-display").textContent = formatClock(state.timerSeconds);
  }
}

// ---------- Chat & Actions ----------

function setChatBusy(busy) {
  $("btn-send-chat").disabled = busy;
  document.querySelectorAll(".quick-prompts .chip").forEach((chip) => {
    chip.disabled = busy;
  });
}

async function sendChatMessage(text) {
  const c = state.currentCourse;
  if (!c || state.sendingChat) return false;
  const trimmed = text.trim();
  if (!trimmed) return false;

  const slug = c.slug;
  state.sendingChat = true;
  c.messages.push({ role: "user", content: trimmed });
  renderChatMessages();
  setChatBusy(true);

  try {
    // Server picks the provider/model configured for the "learn" task.
    const res = await api(`/api/courses/${encodeURIComponent(slug)}/chat`, {
      method: "POST",
      body: JSON.stringify({ message: trimmed }),
    });
    state.sendingChat = false;
    if (state.currentCourse?.slug === slug) {
      state.currentCourse = res.course;
      renderCourseStudio();
    }
    loadDashboard().catch(() => {});
    return true;
  } catch (err) {
    state.sendingChat = false;
    if (state.currentCourse?.slug === slug) {
      const idx = c.messages.findLastIndex((m) => m.role === "user" && m.content === trimmed);
      if (idx >= 0) c.messages.splice(idx, 1);
      renderChatMessages();
    }
    showToast(err.message, true);
    return false;
  } finally {
    state.sendingChat = false;
    setChatBusy(false);
  }
}

async function manualScore(result, kind) {
  const c = state.currentCourse;
  if (!c) return;
  const unitCode = c.focus_unit;
  if (!unitCode) {
    showToast("Select a focus unit in Skill Map first.", true);
    return;
  }
  try {
    const res = await api(`/api/courses/${encodeURIComponent(c.slug)}/score`, {
      method: "POST",
      body: JSON.stringify({
        unit_code: unitCode,
        result,
        kind,
        note: `Manual ${result} (${kind})`,
      }),
    });
    state.currentCourse = res.course;
    renderCourseStudio();
    loadDashboard();
    showToast(`${res.unit_code}: ${res.before}% → ${res.after}%`);
  } catch (err) {
    showToast(err.message, true);
  }
}

// ---------- Modals ----------

function openCreateModal(mode = "course", presetParentSlug = null) {
  $("modal-create").classList.remove("hidden");
  setCreateMode(mode);
  populateParentSelect($("nc-parent"), { selected: presetParentSlug || "" });
  if (state.providers) {
    const plan = state.providers.roles?.plan;
    const prov = plan?.provider || state.providers.active_provider;
    $("create-provider-select").value = prov;
    populateModelSelect($("create-model-select"), prov, plan?.model);
  }
}

function setCreateMode(mode) {
  const isCourse = mode === "course";
  $("create-tab-course").classList.toggle("active", isCourse);
  $("create-tab-goal").classList.toggle("active", !isCourse);
  $("form-new-course").classList.toggle("hidden", !isCourse);
  $("form-new-goal").classList.toggle("hidden", isCourse);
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
  }
  setSettingsCategory(defaultCat);
  $("modal-settings").classList.remove("hidden");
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
  el.classList.add("hidden");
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
  phase: "intro", // intro | loading | questions | evaluating | results | error
  errFrom: "", // start | finish
  questions: [],
  answers: [], // { answer, skipped } per question
  idx: 0,
  busy: false,
  token: 0, // bumps whenever the modal is bound to a fresh run; late responses are dropped
  result: null,
};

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
  dg.phase = "intro";
  dg.errFrom = "";
  dg.questions = [];
  dg.answers = [];
  dg.idx = 0;
  dg.result = null;
  setDgError("");
}

function dgSaveAnswer() {
  if (dg.phase !== "questions" || !dg.questions[dg.idx]) return;
  const text = $("dg-answer").value.trim();
  dg.answers[dg.idx] = { answer: text, skipped: text === "" };
}

function renderDgResults() {
  const res = dg.result || {};
  $("dg-results").innerHTML = (res.results || [])
    .map((r) => {
      const score = Math.max(0, Math.min(100, Math.round(Number(r.score) || 0)));
      return `<li class="dg-result ${r.weak ? "weak" : ""}">
        <span class="dg-result-name">${escapeHtml(r.module || `Module ${r.module_no}`)}${r.weak ? ` <span class="badge badge-warn">Needs work</span>` : ""}</span>
        <span class="dg-result-score">${score}%</span>
        <span class="dg-bar" role="img" aria-label="Score ${score} percent"><span style="width:${score}%"></span></span>
        <p class="dg-verdict">${escapeHtml(r.verdict || "")}</p>
      </li>`;
    })
    .join("");
  const created = res.created || [];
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

function renderDiagnostic(focus = true) {
  const phase = dg.phase;
  const uiState = phase === "error" ? (dg.errFrom === "finish" ? "questions" : "intro") : phase;
  document.querySelectorAll("[data-dg-state]").forEach((el) => {
    el.classList.toggle("hidden", el.dataset.dgState !== uiState);
  });
  $("dg-subtitle").textContent = dg.topic;
  const skip = $("btn-dg-skip");
  const back = $("btn-dg-back");
  const idk = $("btn-dg-idk");
  const primary = $("btn-dg-primary");
  const busyPhase = phase === "loading" || phase === "evaluating";
  document.querySelector("#form-diagnostic .modal-footer").classList.toggle("hidden", busyPhase);

  const last = dg.questions.length - 1;
  if (uiState === "questions") {
    const q = dg.questions[dg.idx];
    const n = dg.questions.length;
    $("dg-count").textContent = `Question ${dg.idx + 1} of ${n}`;
    $("dg-module").textContent = q.module || `Module ${q.module_no}`;
    $("dg-question").innerHTML = renderMarkdown(q.question);
    $("dg-answer").value = dg.answers[dg.idx]?.answer || "";
    $("dg-dots").innerHTML = dg.questions
      .map((_, i) => `<span class="ob-dot ${i === dg.idx ? "current" : i < dg.idx ? "done" : ""}"></span>`)
      .join("");
    $("dg-dots").setAttribute("aria-label", `Question ${dg.idx + 1} of ${n}`);
  }

  skip.classList.add("hidden");
  back.classList.add("hidden");
  idk.classList.add("hidden");
  if (phase === "intro") {
    skip.textContent = "Skip for now";
    skip.classList.remove("hidden");
    primary.textContent = "Start";
  } else if (phase === "questions") {
    back.classList.toggle("hidden", dg.idx === 0);
    idk.classList.remove("hidden");
    primary.textContent = dg.idx === last ? "Finish" : "Next";
  } else if (phase === "results") {
    renderDgResults();
    skip.textContent = "Close";
    skip.classList.remove("hidden");
    primary.textContent = "Start learning";
  } else if (phase === "error") {
    primary.textContent = "Try again";
    if (dg.errFrom === "start") {
      skip.textContent = "Skip for now";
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
  } else if (dg.slug !== slug || dg.phase !== "questions") {
    resetDiagnostic(slug, topic);
  }
  $("modal-diagnostic").classList.remove("hidden");
  renderDiagnostic(!dg.busy);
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
  dg.questions = qs;
  dg.answers = qs.map(() => ({ answer: "", skipped: true }));
  dg.idx = 0;
  dg.phase = "questions";
  renderDiagnostic();
}

function dgNext() {
  if (dg.busy || dg.phase !== "questions") return;
  dgSaveAnswer();
  if (dg.idx < dg.questions.length - 1) {
    dg.idx += 1;
    renderDiagnostic();
  } else {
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
  const { slug, token } = dg;
  setDgError("");
  dg.phase = "evaluating";
  setDgBusy(true);
  renderDiagnostic();
  const answers = dg.questions.map((q, i) => {
    const a = dg.answers[i] || { answer: "", skipped: true };
    return {
      id: q.id,
      module_no: q.module_no,
      question: q.question,
      answer: a.skipped ? "" : a.answer,
      skipped: Boolean(a.skipped),
    };
  });
  let res;
  try {
    res = await api(`/api/courses/${encodeURIComponent(slug)}/diagnostic/finish`, {
      method: "POST",
      body: JSON.stringify({ answers }),
    });
  } catch (err) {
    if (token !== dg.token) return;
    setDgBusy(false);
    dg.phase = "error";
    dg.errFrom = "finish";
    setDgError(err.message || "Could not check your answers.");
    renderDiagnostic();
    return;
  }
  if (token !== dg.token) return;
  setDgBusy(false);
  dg.result = res;
  dg.phase = "results";
  if (state.currentCourse?.slug === slug && res.course) {
    state.currentCourse = res.course;
    renderCourseStudio();
  }
  expandCourses([slug]);
  renderDiagnostic();
  try {
    await loadDashboard();
  } catch (err) {
    showToast(err.message, true);
  }
}

function dgPrimary() {
  if (dg.busy) return;
  if (dg.phase === "intro") dgStart();
  else if (dg.phase === "questions") dgNext();
  else if (dg.phase === "error") {
    if (dg.errFrom === "start") dgStart();
    else dgFinish();
  } else if (dg.phase === "results") {
    const first = dg.result?.created?.[0]?.slug;
    closeModal("modal-diagnostic");
    if (first) openCourse(first);
  }
}

function bindDiagnosticEvents() {
  $("form-diagnostic").addEventListener("submit", (e) => {
    e.preventDefault();
    dgPrimary();
  });
  $("btn-dg-skip").addEventListener("click", () => closeModal("modal-diagnostic"));
  $("btn-dg-back").addEventListener("click", dgBack);
  $("btn-dg-idk").addEventListener("click", dgSkipQuestion);
  $("dg-answer").addEventListener("input", dgSaveAnswer);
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
  $("btn-focus-switch")?.addEventListener("click", () => {
    setFocusMode(!state.focusMode);
    showToast(state.focusMode ? "Focus Mode on (Esc to exit)" : "Focus Mode off");
  });
  $("btn-new-course").addEventListener("click", () => openCreateModal("course"));
  $("btn-dash-course").addEventListener("click", () => openCreateModal("course"));
  $("btn-dash-goal").addEventListener("click", () => openCreateModal("goal"));
  $("btn-dash-onboard").addEventListener("click", openOnboardingModal);
  $("btn-export-anki").addEventListener("click", downloadAnkiCsv);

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
  $("btn-header-new").addEventListener("click", () => openCreateModal("course"));
  $("btn-back-dash").addEventListener("click", () => showView("dashboard"));

  // Theme switcher
  document.querySelectorAll("[data-theme-pick]").forEach((btn) => {
    btn.addEventListener("click", () => applyTheme(btn.dataset.themePick));
  });

  // Bionic Reading & Focus Mode
  $("btn-bionic-toggle")?.addEventListener("click", () => {
    setBionicMode(!state.bionicMode);
    showToast(state.bionicMode ? "Bionic Reading enabled" : "Bionic Reading disabled");
  });
  $("btn-focus-toggle")?.addEventListener("click", () => {
    setFocusMode(!state.focusMode);
    showToast(state.focusMode ? "Focus Mode on (Esc to exit)" : "Focus Mode off");
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && state.focusMode) {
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
  const savedWidth = Number(localStorage.getItem("aristotle_inspector_width"));
  if (studioGrid && savedWidth >= 260 && savedWidth <= 620) {
    studioGrid.style.setProperty("--inspector-width", `${savedWidth}px`);
  }
  if (studioGrid && localStorage.getItem("aristotle_inspector_min") === "1") {
    studioGrid.classList.add("inspector-minimized");
  }

  function toggleInspectorMinMax() {
    if (!studioGrid) return;
    const minimized = studioGrid.classList.toggle("inspector-minimized");
    localStorage.setItem("aristotle_inspector_min", minimized ? "1" : "0");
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
    localStorage.setItem("aristotle_inspector_min", "0");
    resizer.classList.add("dragging");
    resizer.setPointerCapture?.(e.pointerId);

    const onMove = (ev) => {
      const rect = studioGrid.getBoundingClientRect();
      const raw = rect.right - ev.clientX;
      const clamped = Math.max(260, Math.min(620, Math.round(raw)));
      studioGrid.style.setProperty("--inspector-width", `${clamped}px`);
      localStorage.setItem("aristotle_inspector_width", String(clamped));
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
  $("btn-pomo-reset")?.addEventListener("click", () => setPomodoroMode(state.pomoMode, state.pomoDurationMin));
  $("btn-pomo-complete")?.addEventListener("click", completePomodoroSession);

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
      tickTimer();
    }
  });

  // Close Modals
  document.querySelectorAll("[data-close]").forEach((btn) => {
    btn.addEventListener("click", () => closeModal(btn.dataset.close));
  });
  document.querySelectorAll(".modal-overlay").forEach((ov) => {
    ov.addEventListener("click", (e) => {
      if (e.target === ov && ov.dataset.busy !== "1") ov.classList.add("hidden");
    });
  });

  // Create Modal Tabs
  document.querySelectorAll("[data-create-mode]").forEach((btn) => {
    btn.addEventListener("click", () => setCreateMode(btn.dataset.createMode));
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
      openCreateModal("course", addChildBtn.dataset.addChild);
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
    const focusBtn = e.target.closest("[data-focus-unit]");
    if (focusBtn && state.currentCourse) {
      try {
        const updated = await api(`/api/courses/${encodeURIComponent(state.currentCourse.slug)}/focus`, {
          method: "POST",
          body: JSON.stringify({ unit_code: focusBtn.dataset.focusUnit }),
        });
        state.currentCourse = updated;
        renderCourseStudio();
        showToast(`Focus set to unit ${focusBtn.dataset.focusUnit}`);
      } catch (err) {
        showToast(err.message, true);
      }
      return;
    }
    const splitBtn = e.target.closest("[data-split-module]");
    if (splitBtn && state.currentCourse) {
      try {
        const updated = await api(`/api/courses/${encodeURIComponent(state.currentCourse.slug)}/split`, {
          method: "POST",
          body: JSON.stringify({ module_no: Number(splitBtn.dataset.splitModule) }),
        });
        state.currentCourse = updated;
        renderCourseStudio();
        loadDashboard();
        showToast(`Module ${splitBtn.dataset.splitModule} split into units`);
      } catch (err) {
        showToast(err.message, true);
      }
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
    });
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
    input.value = "";
    sendChatMessage(txt).then((ok) => {
      if (!ok && !input.value) input.value = txt;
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

  // Manual Score Buttons
  document.querySelectorAll(".score-btn").forEach((btn) => {
    btn.addEventListener("click", () => manualScore(btn.dataset.result, btn.dataset.kind));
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

  // Timer Buttons
  $("btn-timer-toggle").addEventListener("click", toggleTimer);
  $("btn-timer-reset").addEventListener("click", () => resetTimer((state.currentCourse?.minutes || 45) * 60));

  // New Single Course Form
  $("form-new-course").addEventListener("submit", async (e) => {
    e.preventDefault();
    const btn = $("btn-submit-course");
    btn.disabled = true;
    btn.textContent = "Generating...";
    try {
      const parentSlug = $("nc-parent")?.value || "";
      const res = await api("/api/courses", {
        method: "POST",
        body: JSON.stringify({
          ...(parentSlug ? { parent: parentSlug } : {}),
          topic: $("nc-topic").value.trim(),
          goal: $("nc-goal").value.trim(),
          target: Number($("nc-target").value) || 80,
          minutes: Number($("nc-minutes").value) || 45,
          provider: $("create-provider-select").value,
          model: $("create-model-select").value,
          auto_generate: true,
        }),
      });
      closeModal("modal-create");
      $("form-new-course").reset();
      if (parentSlug) expandCourses([parentSlug]);
      await loadDashboard();
      showToast(`Course "${res.course.topic}" created (${res.generated_by})`);
      await openCourse(res.course.slug);
      if (state.currentCourse?.slug === res.course.slug) openDiagnostic(res.course.slug, res.course.topic);
    } catch (err) {
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
      btn.textContent = "Generate & Create Course";
    }
  });

  // Dynamic Mastery Goal hint text
  const targetHints = {
    "70": "Level 3: understand core concepts and solve with light guidance.",
    "80": "Level 4: solve real work & interview problems independently.",
    "90": "Level 4+: handle tricky edge cases, trade-offs, and debugging.",
    "95": "Level 5: expert mastery — explain every detail from scratch.",
  };
  $("nc-target")?.addEventListener("change", (e) => {
    const hintEl = $("nc-target-hint");
    if (hintEl) hintEl.textContent = targetHints[e.target.value] || "";
  });

  // General Goal -> Auto-Generate Courses Form
  $("form-new-goal").addEventListener("submit", async (e) => {
    e.preventDefault();
    const btn = $("btn-submit-goal");
    btn.disabled = true;
    btn.textContent = "Designing Courses...";
    try {
      const res = await api("/api/goals/generate", {
        method: "POST",
        body: JSON.stringify({
          title: $("ng-title").value.trim(),
          description: $("ng-desc").value.trim(),
          target: Number($("ng-target").value) || 80,
          target_date: $("ng-date").value,
          provider: $("create-provider-select").value,
          model: $("create-model-select").value,
        }),
      });
      closeModal("modal-create");
      $("form-new-goal").reset();
      if (res.parent?.slug) expandCourses([res.parent.slug]);
      await loadDashboard();
      showToast(`Generated ${res.courses.length} courses for "${res.goal.title}"`);
      showView("dashboard");
    } catch (err) {
      showToast(err.message, true);
    } finally {
      btn.disabled = false;
      btn.textContent = "Auto-Generate Courses";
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
  $("create-provider-select").addEventListener("change", (e) => {
    populateModelSelect($("create-model-select"), e.target.value);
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
  applyTheme(localStorage.getItem("aristotle_theme") || "violet");
  setSidebarCollapsed(localStorage.getItem("aristotle_sidebar_collapsed") === "1");
  setBionicMode(localStorage.getItem("aristotle_bionic") === "1");
  setFocusMode(localStorage.getItem("aristotle_focus") === "1");
  bindEvents();
  try {
    await Promise.all([loadProviders(), loadDashboard()]);
  } catch (err) {
    showToast(`Failed to connect to server: ${err.message}`, true);
  }
}

init();
