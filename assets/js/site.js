// The homepage's interactive pieces. Everything here is an enhancement:
// without the script the page shows every Look, shortcut and answer, follows
// the system's light or dark setting and keeps the Mandara Corniche palette.
(() => {
  const root = document.documentElement;
  root.classList.add("js");
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const lightScheme = window.matchMedia("(prefers-color-scheme: light)");
  const store = {
    get: (key) => { try { return window.localStorage.getItem(key); } catch { return null; } },
    set: (key, value) => { try { window.localStorage.setItem(key, value); } catch { /* private window */ } },
  };

  // Light or dark: the system's choice unless the visitor picks one here.
  let scheme = ["light", "dark"].includes(store.get("mandara-scheme")) ? store.get("mandara-scheme") : "auto";
  const isLight = () => (scheme === "auto" ? lightScheme.matches : scheme === "light");

  // Looks: the chosen Look's palette replaces the page's colour tokens, in
  // the visitor's light or dark scheme. The palettes come from the shell's
  // own theme engine (checked by `cargo test -p xtask pages`).
  const ROLES = ["ground", "tile", "tile-2", "soft", "on-soft", "ink", "muted", "accent", "on-accent", "second", "on-second", "third", "on-third"];
  const data = document.getElementById("look-palettes");
  const parsed = data ? JSON.parse(data.textContent) : { palettes: {} };
  const palettes = parsed.palettes;
  const reset = document.querySelector("[data-look-reset]");
  const status = document.querySelector(".looks-status");
  const themeColors = document.querySelectorAll('meta[name="theme-color"]');
  let worn = null;

  // Screenshots follow the page's scheme: a forced scheme turns each light
  // source on or off; "auto" gives the media query back to the browser.
  const lightSources = [...document.querySelectorAll('source[media="(prefers-color-scheme: light)"]')];
  const showPictures = () => {
    for (const source of lightSources) source.media = scheme === "auto" ? "(prefers-color-scheme: light)" : (scheme === "light" ? "all" : "not all");
    const video = document.querySelector(".film-video");
    if (video && video.poster) video.poster = video.dataset[isLight() ? "posterLight" : "posterDark"];
  };

  const paint = () => {
    // With no Look worn and the system's scheme, the stylesheet's own tokens apply.
    const id = worn || (scheme === "auto" ? null : parsed.default);
    const palette = id && palettes[id];
    const mode = isLight() ? "light" : "dark";
    for (const role of ROLES) {
      if (palette) root.style.setProperty(`--${role}`, palette[mode][role]);
      else root.style.removeProperty(`--${role}`);
    }
    root.style.colorScheme = scheme === "auto" ? "" : mode;
    for (const meta of themeColors) {
      if (palette) meta.setAttribute("content", scheme === "auto" ? palette[meta.media.includes("light") ? "light" : "dark"].ground : palette[mode].ground);
    }
  };
  const wear = (id) => {
    worn = id;
    paint();
    if (reset) reset.hidden = id === null;
    if (status) status.textContent = id ? `This page now wears ${palettes[id].name}.` : "Back to Mandara Corniche.";
  };
  for (const input of document.querySelectorAll(".look-input")) {
    input.addEventListener("change", () => input.checked && palettes[input.value] && wear(input.value));
  }
  reset?.addEventListener("click", () => {
    wear(null);
    const selected = document.querySelector(".look-input:checked");
    const destination = selected?.closest(".look-choice")?.hidden ? document.querySelector(".looks-search") : selected;
    destination?.focus();
  });
  lightScheme.addEventListener("change", () => { paint(); showPictures(); });

  const schemeGroup = document.querySelector(".scheme");
  if (schemeGroup) {
    schemeGroup.hidden = false;
    const buttons = [...schemeGroup.querySelectorAll("button")];
    const press = () => { for (const button of buttons) button.setAttribute("aria-pressed", String(button.dataset.scheme === scheme)); };
    for (const button of buttons) {
      button.addEventListener("click", () => {
        scheme = button.dataset.scheme;
        store.set("mandara-scheme", scheme);
        press(); paint(); showPictures();
      });
    }
    press();
  }
  if (scheme !== "auto") { paint(); showPictures(); }

  // Words that breathe: each letter of a .wave word swells in turn. The
  // word stays whole for screen readers.
  if (!reduceMotion.matches) {
    for (const word of document.querySelectorAll(".wave")) {
      const text = word.textContent;
      const from = word.matches(".d-accent") ? 500 : 200;
      word.setAttribute("aria-label", text);
      word.textContent = "";
      // Lines break at the spaces alone: the letters of a word stay together.
      let run = null;
      [...text].forEach((letter, index) => {
        if (/\s/.test(letter)) {
          word.append(letter);
          run = null;
          return;
        }
        if (!run) {
          run = document.createElement("span");
          run.className = "run";
          run.setAttribute("aria-hidden", "true");
          word.append(run);
        }
        const span = document.createElement("span");
        span.className = "ch";
        span.style.setProperty("--i", String(index));
        span.textContent = letter;
        run.append(span);
      });
      word.style.setProperty("--from", String(from));
      word.classList.add("wave-ready");
    }
  }

  // The slider preview: a native range input drawn in each Studio design.
  const preview = document.querySelector(".slider-preview");
  if (preview) {
    const range = preview.querySelector(".slider-input");
    const output = preview.querySelector(".slider-value");
    const segments = preview.querySelectorAll(".slider-segs i");
    const show = () => {
      const value = Number(range.value);
      preview.style.setProperty("--v", String(value / 100));
      output.textContent = `${value}%`;
      const lit = Math.round(value / 10);
      segments.forEach((segment, index) => segment.classList.toggle("on", index < lit));
    };
    range.addEventListener("input", show);
    range.addEventListener("pointerdown", () => preview.classList.add("is-dragging"));
    for (const end of ["pointerup", "pointercancel", "blur"]) range.addEventListener(end, () => preview.classList.remove("is-dragging"));
    for (const design of document.querySelectorAll('input[name="slider-design"]')) {
      design.addEventListener("change", () => { preview.dataset.design = design.value; });
    }
    show();
  }

  // Shortcuts: search and group filters over the real default keybinds.
  const binds = [...document.querySelectorAll(".bind")];
  const search = document.getElementById("keys-search");
  const groups = document.querySelector(".keys-groups");
  const count = document.querySelector(".keys-count");
  if (binds.length && search && groups && count) {
    groups.hidden = false;
    let group = "all";
    const haystack = new Map(binds.map((bind) => [bind, `${bind.textContent} ${bind.dataset.mods} ${bind.dataset.key}`.toLowerCase()]));
    const filter = () => {
      const words = search.value.toLowerCase().split(/\s+/).filter(Boolean);
      let shown = 0;
      for (const bind of binds) {
        const text = haystack.get(bind);
        const visible = (group === "all" || bind.dataset.group === group) && words.every((word) => text.includes(word));
        bind.hidden = !visible;
        if (visible) shown += 1;
      }
      count.textContent = shown === 0 ? "No shortcut matches." : `${shown} shortcut${shown === 1 ? "" : "s"}`;
    };
    search.addEventListener("input", filter);
    for (const button of groups.querySelectorAll("button")) {
      button.addEventListener("click", () => {
        group = button.dataset.group;
        for (const other of groups.querySelectorAll("button")) other.setAttribute("aria-pressed", String(other === button));
        filter();
      });
    }
  }

  // The film: its sources load only after the page has painted, never with
  // reduced motion until asked, and its controls appear only once it has a
  // frame. Without a video file the poster stays, as designed. The controls
  // are a player's: the place in the film, play or pause, mute or unmute, and
  // full screen.
  const film = document.querySelector(".film");
  const video = film?.querySelector("video");
  if (film && video) {
    const controls = film.querySelector(".film-controls");
    const play = film.querySelector('[data-film="play"]');
    const sound = film.querySelector('[data-film="sound"]');
    const full = film.querySelector('[data-film="full"]');
    const seek = film.querySelector(".film-seek");
    const time = film.querySelector(".film-time");
    const name = (button, text) => { button.setAttribute("aria-label", text); button.title = text; };
    // Full screen takes the whole figure, so the controls come along; where
    // only the video itself can go full screen (iPhone), it uses its own.
    const fullElement = () => document.fullscreenElement || document.webkitFullscreenElement;
    const canFull = Boolean(film.requestFullscreen || film.webkitRequestFullscreen || video.webkitEnterFullscreen);
    const label = () => {
      film.classList.toggle("is-paused", video.paused);
      film.classList.toggle("is-muted", video.muted);
      film.classList.toggle("is-full", fullElement() === film);
      name(play, video.paused ? "Play" : "Pause");
      name(sound, video.muted ? "Unmute" : "Mute");
      name(full, fullElement() === film ? "Exit full screen" : "Full screen");
    };
    const toggleFull = () => {
      if (fullElement()) (document.exitFullscreen || document.webkitExitFullscreen).call(document);
      else if (film.requestFullscreen) film.requestFullscreen().catch(() => {});
      else if (film.webkitRequestFullscreen) film.webkitRequestFullscreen();
      else if (video.webkitEnterFullscreen) video.webkitEnterFullscreen();
    };
    const attach = () => {
      video.poster = video.dataset[isLight() ? "posterLight" : "posterDark"];
      if (reduceMotion.matches) video.removeAttribute("autoplay");
      for (const source of video.querySelectorAll("source[data-src]")) source.src = source.dataset.src;
      video.load();
    };
    full.hidden = !canFull;
    // The "Coloured by your wallpaper" chip overlaps the film's lower edge on
    // narrower screens; the controls sit just above it rather than under it.
    // Layout offsets, not on-screen boxes, so entrance motion doesn't count.
    const chip = film.parentElement.querySelector(".hero-chip");
    const clear = () => {
      if (!chip || chip.offsetParent !== film.offsetParent) return;
      const across = chip.offsetLeft < film.offsetLeft + film.offsetWidth && chip.offsetLeft + chip.offsetWidth > film.offsetLeft;
      const into = film.offsetTop + film.offsetHeight - chip.offsetTop;
      film.style.setProperty("--film-clear", `${across && into > 0 ? Math.ceil(into) : 0}px`);
    };
    if ("ResizeObserver" in window) new ResizeObserver(clear).observe(film);
    document.fonts?.ready.then(clear);
    clear();
    video.addEventListener("loadeddata", () => { controls.hidden = false; label(); });
    video.addEventListener("playing", () => { film.classList.add("is-playing"); label(); });
    video.addEventListener("pause", label);
    video.addEventListener("volumechange", label);
    document.addEventListener("fullscreenchange", label);
    document.addEventListener("webkitfullscreenchange", label);
    // The seek bar follows the film, and the film follows the seek bar. While
    // one jump is still loading only the newest place asked for is kept.
    const clockText = (seconds) => `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, "0")}`;
    let wanted = null;
    let going = null;
    const follow = () => {
      const { duration } = video;
      const known = Number.isFinite(duration) && duration > 0;
      seek.hidden = time.hidden = !known;
      if (!known) return;
      const at = wanted ?? video.currentTime;
      seek.max = String(duration);
      seek.value = String(at);
      seek.style.setProperty("--at", `${(at / duration) * 100}%`);
      const spoken = `${clockText(at)} of ${clockText(duration)}`;
      seek.setAttribute("aria-valuetext", spoken);
      time.textContent = `${clockText(at)} / ${clockText(duration)}`;
    };
    const go = () => { going = wanted; video.currentTime = going; };
    const jump = (to) => {
      // Not the very end: there the film starts over.
      wanted = Math.min(Math.max(to, 0), Math.max(video.duration - 0.1, 0));
      if (!video.seeking) go();
      follow();
      wake();
    };
    video.addEventListener("seeked", () => {
      if (wanted !== null && wanted !== going) { go(); return; }
      wanted = null;
      follow();
    });
    for (const change of ["loadedmetadata", "durationchange", "timeupdate"]) video.addEventListener(change, follow);
    seek.addEventListener("input", () => jump(Number(seek.value)));
    // Arrows step five seconds and Page Up and Down fifteen; Home and End are
    // the range's own.
    const STEPS = { ArrowRight: 5, ArrowUp: 5, ArrowLeft: -5, ArrowDown: -5, PageUp: 15, PageDown: -15 };
    seek.addEventListener("keydown", (event) => {
      const step = STEPS[event.key];
      if (!step || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      event.preventDefault();
      jump((wanted ?? video.currentTime) + step);
    });
    const togglePlay = () => (video.paused ? video.play().catch(() => {}) : video.pause());
    play.addEventListener("click", togglePlay);
    sound.addEventListener("click", () => {
      video.muted = !video.muted;
      if (!video.muted && video.paused) video.play().catch(() => {});
    });
    full.addEventListener("click", toggleFull);
    // As in a player, the controls show while the pointer moves over the
    // film and rest a moment after it stops or leaves (full screen included).
    let idle = 0;
    const rest = () => { window.clearTimeout(idle); film.classList.remove("is-active"); };
    const wake = () => { window.clearTimeout(idle); film.classList.add("is-active"); idle = window.setTimeout(rest, 2500); };
    film.addEventListener("pointermove", wake);
    film.addEventListener("pointerdown", wake);
    film.addEventListener("pointerleave", rest);
    video.addEventListener("dblclick", toggleFull);
    // A click anywhere on the film plays or pauses it, as in any player; the
    // buttons keep their own jobs. A button clicked with the mouse gives its
    // focus back, so Space afterwards plays or pauses instead of pressing it again.
    film.addEventListener("click", (event) => {
      const button = event.target.closest("button");
      if (button) { if (event.detail > 0) button.blur(); return; }
      if (event.target === seek) return;
      if (!controls.hidden) togglePlay();
    });
    // Off screen, the film rests. "seen" is how much of it is on screen.
    let seen = 0;
    new IntersectionObserver(([entry]) => {
      seen = entry.intersectionRatio;
      if (!entry.isIntersecting && !video.paused) { video.pause(); film.dataset.rested = "true"; }
      else if (entry.isIntersecting && film.dataset.rested) { delete film.dataset.rested; video.play().catch(() => {}); }
    }, { threshold: [0, 0.5] }).observe(film);
    // Space plays or pauses the film while at least half of it is on screen,
    // or in full screen, unless something that takes Space itself has focus.
    const takesSpace = "input:not([type='range']), textarea, select, button, a[href], summary, [contenteditable]:not([contenteditable='false']), [role='button'], [role='checkbox'], [role='radio'], [role='switch'], [role='tab'], [role='slider'], [role='menuitem'], [role='option']";
    document.addEventListener("keydown", (event) => {
      if (event.key !== " " || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || controls.hidden) return;
      if (fullElement() !== film && seen < 0.5) return;
      if (event.target instanceof Element && event.target.closest(takesSpace)) return;
      event.preventDefault();
      if (event.repeat) return;
      togglePlay();
      wake();
    });
    const later = () => ("requestIdleCallback" in window ? window.requestIdleCallback(attach, { timeout: 2500 }) : window.setTimeout(attach, 1200));
    if (document.readyState === "complete") later();
    else window.addEventListener("load", later, { once: true });
  }

  // Entrances: each section's parts rise in turn as it arrives.
  if ("IntersectionObserver" in window) {
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        entry.target.classList.add("is-in");
        observer.unobserve(entry.target);
      }
    }, { rootMargin: "0px 0px -8% 0px" });
    const facts = document.querySelector(".facts");
    if (facts) observer.observe(facts);
    if (!reduceMotion.matches) {
      for (const part of document.querySelectorAll(".section-head, .gallery .surface, .design-picker, .looks-picker, .bars-picker, .bento .piece, .studio-grid > *, .departure, .language-cloud, .arabic-shot, .shelf-group, .build-grid > *, .keys-panel, .install-grid > *, .question, .foot-cta")) {
        const siblings = [...part.parentElement.children];
        part.classList.add("reveal");
        part.style.setProperty("--i", String(Math.min(siblings.indexOf(part), 6)));
        observer.observe(part);
      }
    }
  } else {
    document.querySelector(".facts")?.classList.add("is-in");
  }

  // Alexandria's local time, for the footer.
  const clock = document.querySelector(".alexandria-time");
  if (clock) {
    const format = new Intl.DateTimeFormat("en-GB", { timeZone: "Africa/Cairo", hour: "2-digit", minute: "2-digit" });
    const tick = () => {
      const now = new Date();
      clock.textContent = format.format(now);
      clock.dateTime = now.toISOString();
    };
    tick();
    window.setInterval(tick, 30_000);
  }
})();
