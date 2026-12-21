// Pwn handbook. The five projects share one theme preference and menu.
(() => {
    "use strict";
    const root = document.documentElement;
    const toggle = document.querySelector(".pwn-mode");
    const reduced = matchMedia("(prefers-reduced-motion: reduce)");
    function setTheme(value) {
        const light = value === "light" || value === "dayshift";
        const theme = light ? "light" : "dark";
        root.dataset.theme = theme;
        document.querySelector('meta[name="color-scheme"]').content = theme;
        document.querySelector('meta[name="theme-color"]').content = light ? "#F5F7F9" : "#050507";
        toggle.setAttribute("aria-pressed", String(light));
        toggle.title = light ? "Switch to dark mode" : "Switch to light mode";
    }
    function restoreTheme() {
        try {
            setTheme(localStorage.getItem("rfs-theme") || localStorage.getItem("color-scheme"));
        } catch {
            setTheme(root.dataset.theme);
        }
    }
    restoreTheme();
    toggle.hidden = false;
    addEventListener("storage", event => {
        if (event.key === null || event.key === "rfs-theme" || event.key === "color-scheme") restoreTheme();
    });
    addEventListener("pageshow", event => { if (event.persisted) restoreTheme(); });
    toggle.addEventListener("click", () => {
        const change = () => {
            setTheme(root.dataset.theme === "light" ? "dark" : "light");
            try {
                localStorage.setItem("rfs-theme", root.dataset.theme);
                localStorage.setItem("color-scheme", root.dataset.theme);
            } catch { /* The page also works with storage blocked. */ }
        };
        if (reduced.matches || !document.startViewTransition) return change();
        const bounds = toggle.getBoundingClientRect();
        const x = bounds.left + bounds.width / 2, y = bounds.top + bounds.height / 2;
        const radius = Math.ceil(Math.hypot(Math.max(x, innerWidth - x), Math.max(y, innerHeight - y))) + 1;
        const transition = document.startViewTransition(change);
        const reveal = transition.ready.then(() => root.animate(
            { clipPath: ["circle(0px at " + x + "px " + y + "px)", "circle(" + radius + "px at " + x + "px " + y + "px)"] },
            { duration: 520, easing: "cubic-bezier(.22,.61,.36,1)", pseudoElement: "::view-transition-new(root)" }
        ));
        Promise.allSettled([reveal, transition.updateCallbackDone, transition.finished]);
    });
    const menu = document.querySelector(".pwn-menu");
    if (!menu) return;
    const links = document.getElementById(menu.getAttribute("aria-controls"));
    menu.hidden = false;
    const close = () => menu.setAttribute("aria-expanded", "false");
    menu.addEventListener("click", () => {
        menu.setAttribute("aria-expanded", String(menu.getAttribute("aria-expanded") !== "true"));
    });
    links.addEventListener("click", close);
    new ResizeObserver(() => {
        if (!menu.getClientRects().length) close();
    }).observe(menu);
    document.addEventListener("keydown", event => {
        if (event.key === "Escape" && menu.getAttribute("aria-expanded") === "true") {
            close();
            menu.focus();
        }
    });
    for (const type of ["click", "focusin"]) {
        document.addEventListener(type, event => {
            if (!links.contains(event.target) && !menu.contains(event.target)) close();
        });
    }
})();

(() => {
  "use strict";

  const byId = id => document.getElementById(id);
  const root = document.documentElement;
  root.classList.add("interactive");
  if (!byId("pipeline")) return;

  const scroll = byId("page-scroll");
  const navigation = byId("page-links");
  const sections = Array.from(navigation.querySelectorAll('a[href^="#"]'), link => ({
    link, section: byId(link.hash.slice(1))
  }));
  function markSection() {
    const edge = scroll.getBoundingClientRect().top + Math.min(scroll.clientHeight / 3, 180);
    for (const { link, section } of sections) {
      const bounds = section.getBoundingClientRect();
      if (bounds.top <= edge && edge < bounds.bottom) link.setAttribute("aria-current", "location");
      else link.removeAttribute("aria-current");
    }
  }
  scroll.addEventListener("scroll", markSection, { passive: true });
  new ResizeObserver(markSection).observe(byId("top"));

  const terminal = byId("terminal");
  const highlight = byId("highlight");
  const themes = document.querySelector("[data-rfs-segmented]");
  const skins = {
    dawn: ["LX 263 Dawn", "cyclorama-dawn"],
    steel: ["LX 263 Steel", "cyclorama-steel"],
    day: ["LX 512 Day", "alabaster-day"]
  };
  function showSkin(skin) {
    terminal.dataset.skin = skin;
    const [label, setting] = skins[skin];
    byId("skin-label").textContent = label;
    byId("theme-name").textContent = setting;
  }
  themes.addEventListener("change", event => showSkin(event.target.dataset.skin));
  // Set the initial preview before the kit initializes its roving radio focus.
  if (root.dataset.theme === "light") {
    for (const button of themes.querySelectorAll("[data-skin]")) {
      button.setAttribute("aria-checked", String(button.dataset.skin === "day"));
    }
    showSkin("day");
  }
  function showHighlights() {
    terminal.dataset.highlight = highlight.checked ? "on" : "off";
  }
  highlight.addEventListener("change", showHighlights);
  showHighlights();

  const layouts = document.querySelectorAll("[data-layout]");
  const shortcuts = {
    side: ["D", "opens a pane beside the active one."],
    stack: ["E", "opens a pane below the active one."],
    zoom: ["Z", "zooms the focused pane. Press it again to restore the split."]
  };
  // All descriptions contribute to sizing. Expose just the selected one.
  const hint = byId("layout-hint");
  const variants = Object.entries(shortcuts).map(([name, [key, action]]) => {
    const line = document.createElement("span");
    for (const label of ["Ctrl", "Shift", key]) {
      if (line.childNodes.length) line.append(" + ");
      const kbd = document.createElement("kbd");
      kbd.textContent = label;
      line.append(kbd);
    }
    line.append(" ", action);
    line.dataset.description = name;
    return line;
  });
  function selectLayout(layout) {
    terminal.dataset.arrangement = layout;
    for (const choice of layouts) {
      choice.setAttribute("aria-pressed", String(choice.dataset.layout === layout));
    }
    for (const line of variants) {
      line.setAttribute("aria-hidden", String(line.dataset.description !== layout));
    }
  }
  selectLayout(terminal.dataset.arrangement);
  hint.replaceChildren(...variants);
  for (const button of layouts) {
    button.addEventListener("click", () => selectLayout(button.dataset.layout));
  }

  const query = byId("query");
  const clear = byId("clear");
  const results = byId("results");
  const rows = Array.from(results.children);
  function updateScrollFocus() {
    for (const panel of [results, ...document.querySelectorAll(".pane")]) {
      if (panel.scrollHeight > panel.clientHeight + 1) panel.tabIndex = 0;
      else panel.removeAttribute("tabindex");
    }
  }
  const panelSize = new ResizeObserver(updateScrollFocus);
  for (const panel of [results, ...document.querySelectorAll(".pane")]) panelSize.observe(panel);
  document.fonts.ready.then(updateScrollFocus);
  const normalize = text => text.toLowerCase().replaceAll("control", "ctrl").replace(/[+\s]+/g, "");
  function filterShortcuts() {
    const term = normalize(query.value);
    let count = 0;
    for (const row of rows) {
      row.hidden = !normalize(row.textContent).includes(term);
      if (!row.hidden) count++;
    }
    clear.hidden = !query.value;
    results.scrollTop = 0;
    updateScrollFocus();
    const label = count === 1 ? "shortcut" : "shortcuts";
    byId("filter-status").textContent = !term ? "" :
      count ? `[i] ${count} ${label} found` : "No matches. Clear the filter to see all shortcuts.";
  }
  query.addEventListener("input", filterShortcuts);
  clear.addEventListener("click", () => {
    query.value = "";
    filterShortcuts();
    query.focus();
  });
  filterShortcuts();

  // The kit writes to the clipboard. Keep the visible command selectable on denial.
  const toasts = byId("rfs-toast-stack");
  let timer;
  document.addEventListener("rfs:copy", event => {
    const { copied } = event.detail;
    if (copied) {
      window.RFS.triggerIconMotion(event.target);
    } else {
      const range = document.createRange();
      range.selectNodeContents(event.target.closest(".rfs-code-card").querySelector("code"));
      const selection = getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
    }
    const note = document.createElement("p");
    note.className = copied ? "rfs-toast is-ok" : "rfs-toast is-fail";
    note.textContent = copied ? "[ok] Command copied" : "[x] Clipboard unavailable. Copy the selected command manually.";
    toasts.replaceChildren(note);
    clearTimeout(timer);
    timer = setTimeout(() => toasts.replaceChildren(), copied ? 2200 : 4800);
  });

  function revealGuide() {
    const target = byId(location.hash.slice(1));
    const article = target?.closest("details");
    if (article && !article.open) {
      article.open = true;
      article.scrollIntoView({ block: "start", behavior: "instant" });
    }
  }
  window.addEventListener("hashchange", revealGuide);
  revealGuide();
})();
