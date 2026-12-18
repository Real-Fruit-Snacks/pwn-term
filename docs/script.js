(() => {
  "use strict";

  const byId = id => document.getElementById(id);
  const root = document.documentElement;
  const toggle = byId("theme-toggle");
  function syncTheme() {
    const light = root.dataset.theme === "light";
    toggle.setAttribute("aria-pressed", String(light));
    toggle.title = light ? "Switch to dark mode" : "Switch to light mode";
  }
  syncTheme();
  toggle.addEventListener("click", () => {
    const apply = () => {
      const next = root.dataset.theme === "light" ? "dark" : "light";
      setPageTheme(next);
      syncTheme();
      try { localStorage.setItem("rfs-theme", next); } catch {}
    };
    if (document.startViewTransition && motion.matches) document.startViewTransition(apply);
    else apply();
  });

  root.classList.add("interactive");
  if (!byId("pipeline")) return;

  const scroll = byId("page-scroll");
  const menu = byId("menu");
  const navigation = byId("navigation");
  const motion = matchMedia("(prefers-reduced-motion: no-preference)");

  function closeMenu() {
    menu.setAttribute("aria-expanded", "false");
  }

  menu.addEventListener("click", () => {
    menu.setAttribute("aria-expanded", String(menu.getAttribute("aria-expanded") !== "true"));
  });
  navigation.addEventListener("click", closeMenu);
  new ResizeObserver(() => {
    if (!menu.getClientRects().length) closeMenu();
  }).observe(menu);
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && menu.getAttribute("aria-expanded") === "true") {
      closeMenu();
      menu.focus();
    }
  });
  for (const type of ["click", "focusin"]) {
    document.addEventListener(type, event => {
      if (!navigation.contains(event.target) && !menu.contains(event.target)) closeMenu();
    });
  }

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
  function selectLayout(layout) {
    terminal.dataset.arrangement = layout;
    for (const choice of layouts) {
      choice.setAttribute("aria-pressed", String(choice.dataset.layout === layout));
    }
    const [key, action] = shortcuts[layout];
    const keycap = text => {
      const kbd = document.createElement("kbd");
      kbd.textContent = text;
      return kbd;
    };
    byId("layout-hint").replaceChildren(
      keycap("Ctrl"), " + ", keycap("Shift"), " + ", keycap(key), " ", action
    );
  }
  for (const button of layouts) {
    button.addEventListener("click", () => selectLayout(button.dataset.layout));
  }

  const query = byId("query");
  const clear = byId("clear");
  const rows = Array.from(byId("results").children);
  const normalize = text => text.toLowerCase().replaceAll("control", "ctrl").replace(/[+\s]+/g, "");
  function filterShortcuts() {
    const term = normalize(query.value);
    let count = 0;
    for (const row of rows) {
      row.hidden = !normalize(row.textContent).includes(term);
      if (!row.hidden) count++;
    }
    clear.hidden = !query.value;
    const label = count === 1 ? "shortcut" : "shortcuts";
    byId("filter-status").textContent = !term ? "" :
      count ? `[i] ${count} ${label} found` : "No matching shortcuts. Try a key or clear the filter.";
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
