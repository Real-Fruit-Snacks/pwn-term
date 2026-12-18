(() => {
  "use strict";

  const byId = id => document.getElementById(id);
  const root = document.documentElement;
  const toggle = byId("theme-toggle");
  const preview = byId("terminal");
  const palettes = document.querySelector(".preview [role=radiogroup]");
  const highlighter = byId("highlight");

  function syncTheme() {
    const light = root.dataset.theme === "light";
    toggle.setAttribute("aria-pressed", String(light));
    toggle.title = light ? "Switch to LX 263 Dark" : "Switch to LX 512 Light";
    const skin = light ? "day" : "dawn";
    const choice = palettes.querySelector(`[data-skin="${skin}"]`);
    if (palettes.dataset.rfsSegBound) {
      choice.click();
    } else {
      // Initialize the saved selection before the kit binds its roving radio group.
      palettes.querySelectorAll("button").forEach(button => {
        button.setAttribute("aria-checked", String(button === choice));
      });
    }
    preview.dataset.skin = skin;
  }
  syncTheme();
  toggle.addEventListener("click", () => {
    const theme = root.dataset.theme === "light" ? "dark" : "light";
    const apply = () => {
      setPageTheme(theme);
      syncTheme();
      try { localStorage.setItem("rfs-theme", theme); } catch {}
    };
    if (document.startViewTransition && matchMedia("(prefers-reduced-motion: no-preference)").matches) {
      document.startViewTransition(apply);
    } else {
      apply();
    }
  });
  palettes.addEventListener("change", event => {
    preview.dataset.skin = event.target.dataset.skin;
  });
  function showHighlights() {
    preview.dataset.highlight = highlighter.checked ? "on" : "off";
    preview.querySelector(".hl-state").textContent = highlighter.checked ? "ON" : "OFF";
  }
  highlighter.addEventListener("change", showHighlights);
  showHighlights();

  const nav = byId("navigation");
  const menu = document.querySelector(".nav-toggle");
  function showMenu(open) {
    menu.setAttribute("aria-expanded", String(open));
    nav.classList.toggle("open", open);
  }
  document.addEventListener("click", event => {
    showMenu(menu.contains(event.target) && !nav.classList.contains("open"));
  });
  document.addEventListener("keydown", event => {
    if (event.key === "Escape" && nav.classList.contains("open")) {
      showMenu(false);
      menu.focus();
    }
  });
  document.querySelector(".masthead").addEventListener("focusout", event => {
    if (!event.currentTarget.contains(event.relatedTarget)) showMenu(false);
  });

  // Pipeline and command panels share keyboard behavior and browser find support.
  function bindTabs(group) {
    const tabs = [...group.querySelectorAll('[role="tab"]')];
    const list = group.querySelector('[role="tablist"]');
    const stage = list.classList.contains("stages");
    const panel = tab => byId(tab.getAttribute("aria-controls"));
    const activate = (next, focus = false) => {
      tabs.forEach(tab => {
        const selected = tab === next;
        tab.setAttribute("aria-selected", String(selected));
        tab.tabIndex = selected ? 0 : -1;
        if (selected) panel(tab).removeAttribute("hidden");
        else panel(tab).setAttribute("hidden", "until-found");
      });
      if (stage) byId("position").textContent = `0${tabs.indexOf(next) + 1} / 04`;
      if (focus) next.focus({ preventScroll: true });
    };
    const step = delta => {
      const index = tabs.findIndex(tab => tab.tabIndex === 0);
      return tabs[(index + delta + tabs.length) % tabs.length];
    };
    tabs.forEach(tab => {
      tab.addEventListener("click", () => activate(tab));
      panel(tab).addEventListener("beforematch", () => activate(tab));
    });
    list.addEventListener("keydown", event => {
      const jump = stage && matchMedia("(max-width: 44em)").matches ? 2 : 1;
      const next = {
        ArrowLeft: step(-1), ArrowRight: step(1), ArrowUp: step(-jump), ArrowDown: step(jump),
        Home: tabs[0], End: tabs.at(-1)
      }[event.key];
      if (!next) return;
      event.preventDefault();
      activate(next, true);
    });
    if (stage) {
      document.querySelectorAll("[data-step]").forEach(button => {
        button.addEventListener("click", () => activate(step(Number(button.dataset.step))));
      });
    }
  }
  document.querySelectorAll("[data-tabs]").forEach(bindTabs);
  document.querySelectorAll("[data-open]").forEach(link => {
    link.addEventListener("click", () => byId("tab-" + link.dataset.open).click());
  });

  // Only use sample values. Never accept a real credential or execute a command.
  const samples = [
    ["@", "dc01 · IP", "10.10.10.161", "Insert the pane’s target address or hostname."],
    ["@", "dc01 · Host", "dc01.htb.local", "Use the host label stored with the target."],
    ["#", "demo · Masked", "demo / ********", "The native palette masks credentials until you reveal them. This sample contains no secret."],
    ["#", "guest · Masked", "guest / ********", "Only the sample username and mask are available to copy."],
    ["?", "Target folder", "cd ~/pwn-broker/active/forest/targets/dc01", "The native palette fills known playbook placeholders and asks for the remaining values."],
    ["?", "Workspace status", "pwn-term status --json", "This sample playbook entry prints the current workspace as JSON."],
    ["/", "Serve URL", "http://10.10.14.8:8000/", "The native palette builds transfer commands from the active broker file list."],
    ["/", "notes.txt", "http://10.10.14.8:8000/notes.txt", "This sample shows the local serve URL for one file."]
  ];
  const query = byId("query");
  const results = byId("results");
  const snippet = byId("snippet");
  const snippetCopy = byId("insert").querySelector(".copy");
  const prefixes = [...document.querySelectorAll(".prefixes button")];

  function selectSample(button, [, , text, note]) {
    for (const row of results.children) {
      row.setAttribute("aria-pressed", String(row === button));
      row.querySelector("code").textContent = row === button ? "Selected" : "Insert";
    }
    snippet.textContent = text;
    snippetCopy.disabled = false;
    snippetCopy.dataset.rfsCopyText = text;
    snippetCopy.removeAttribute("data-copied");
    byId("source-note").textContent = note;
  }

  function filterSamples() {
    const term = query.value.trim().toLowerCase();
    const prefix = term && prefixes.find(button => button.textContent.startsWith(term[0]));
    const filter = prefix ? term.slice(1).trim() : term;
    prefixes.forEach(button => button.setAttribute("aria-pressed", String(button === prefix)));
    results.replaceChildren();
    for (const sample of samples) {
      const [key, label, value] = sample;
      if (prefix && key !== term[0]) continue;
      const source = prefixes.find(button => button.textContent.startsWith(key)).textContent;
      const text = [source, label, value].join(" ").toLowerCase();
      let pos = 0;
      for (const char of text) if (char === filter[pos]) pos++;
      if (pos !== filter.length) continue;
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = key + " " + label;
      button.setAttribute("aria-pressed", "false");
      const action = document.createElement("code");
      action.textContent = "Insert";
      button.append(action);
      button.addEventListener("click", () => selectSample(button, sample));
      results.append(button);
      if (results.childElementCount === 1) selectSample(button, sample);
    }
    if (!results.childElementCount) {
      snippetCopy.disabled = true;
      snippetCopy.removeAttribute("data-copied");
      snippetCopy.dataset.rfsCopyText = "";
      snippet.textContent = "[empty]";
      byId("source-note").textContent = "";
      const empty = document.createElement("p");
      empty.textContent = "No matching samples. Try @ or clear the filter.";
      results.append(empty);
    }
  }
  prefixes.forEach(button => button.addEventListener("click", () => {
    query.value = button.textContent[0];
    filterSamples();
    query.focus({ preventScroll: true });
  }));
  query.addEventListener("input", filterSamples);
  results.addEventListener("keydown", event => {
    const next = event.key === "ArrowDown" ? event.target.nextElementSibling :
      event.key === "ArrowUp" ? event.target.previousElementSibling || query : null;
    if (!next) return;
    event.preventDefault();
    next.focus();
  });
  query.addEventListener("keydown", event => {
    if (event.key === "Enter" || event.key === "ArrowDown") {
      event.preventDefault();
      results.querySelector("button")?.focus();
    }
  });
  filterSamples();
  document.addEventListener("keydown", event => {
    if (event.ctrlKey && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "k") {
      event.preventDefault();
      showMenu(false);
      byId("tab-insert").click();
      query.focus({ preventScroll: true });
      query.select();
      byId("commands").scrollIntoView();
    }
  });

  // rfs-motion.js owns clipboard writes and reports the outcome through rfs:copy.
  const region = byId("rfs-toast-stack");
  let dismiss;
  function feedback(copied, source) {
    const toast = document.createElement("p");
    toast.className = "rfs-toast " + (copied ? "is-ok" : "is-fail");
    toast.textContent = copied ? "[ok] Copied to clipboard." : "[x] Clipboard unavailable. Copy the selected text manually.";
    if (!copied) {
      const range = document.createRange();
      range.selectNodeContents(source);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
    }
    region.replaceChildren(toast);
    clearTimeout(dismiss);
    dismiss = setTimeout(() => region.replaceChildren(), copied ? 2000 : 4500);
  }
  document.querySelectorAll(".copy").forEach(button => {
    const source = button.closest(".rfs-code-card").querySelector("pre code");
    button.dataset.rfsCopyText = source.textContent;
    button.addEventListener("rfs:copy", event => feedback(event.detail.copied, source));
  });
  preview.addEventListener("click", async event => {
    const token = event.target.closest("em");
    if (!token || !highlighter.checked || !event.ctrlKey) return;
    try {
      await navigator.clipboard.writeText(token.textContent);
      feedback(true, token);
    } catch {
      feedback(false, token);
    }
  });
})();
