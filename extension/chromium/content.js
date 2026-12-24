(() => {
  const ext = globalThis.browser || globalThis.chrome;
  const origin = location.hostname;
  if (!origin) return;

  const send = async (action, payload) => {
    try { return await ext.runtime.sendMessage({ action, payload }); }
    catch { return { ok: false }; }
  };

  const visible = (el) => !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);

  const userField = (pw) => {
    const form = pw.form || document;
    return form.querySelector('input[autocomplete="username"], input[type="email"], input[name*="user" i], input[name*="email" i], input[name*="login" i], input[type="text"]');
  };

  const eventInput = (e) => {
    const path = e.composedPath ? e.composedPath() : [e.target];
    for (const n of path) if (n instanceof HTMLInputElement) return n;
    return null;
  };

  const isLoginText = (el) => {
    if (!(el instanceof HTMLInputElement) || el.type === "password" || el.type === "hidden") return false;
    const ac = (el.getAttribute("autocomplete") || "").toLowerCase();
    const nm = ((el.name || "") + " " + (el.id || "") + " " + (el.placeholder || "")).toLowerCase();
    return ac === "username" || ac === "email" || el.type === "email" || /user|email|login|phone|account/.test(nm);
  };

  const findPassword = (scope) => {
    const list = [...scope.querySelectorAll('input[type="password"]')];
    return list.find(visible) || list[0] || null;
  };

  const passwordFor = (el) => {
    if (!(el instanceof HTMLInputElement)) return null;
    if (el.type === "password") return el;
    if (!isLoginText(el)) return null;
    const scope = el.form || el.closest("form") || document;
    return findPassword(scope);
  };

  const setVal = (el, val) => {
    if (!el) return;
    el.focus();
    try { el.select(); } catch {}
    let done = false;
    try { done = document.execCommand("insertText", false, val) && el.value === val; } catch {}
    if (!done) {
      const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, "value");
      if (desc && desc.set) desc.set.call(el, val); else el.value = val;
    }
    const input = typeof InputEvent === "function"
      ? new InputEvent("input", { bubbles: true, inputType: "insertText", data: val })
      : new Event("input", { bubbles: true });
    el.dispatchEvent(input);
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };

  // New/changed password: ask Xybor to show the small Save popup.
  const offerSave = async (pw) => {
    if (!pw.value) return;
    const username = userField(pw)?.value?.trim() || "";
    const payload = { origin, site: origin.replace(/^www\./, ""), username, password: pw.value };
    const key = "xybor_offered_" + origin + "_" + username;
    const fp = pw.value.length + ":" + pw.value;
    try { if (localStorage.getItem(key) === fp) return; localStorage.setItem(key, fp); } catch {}
    await send("request_save", payload);
  };

  // Xybor chip beside focused login fields; asks Xybor for the fill popup.
  let chip = null, chipFor = null, lastReq = 0, lastPw = null, suppressUntil = 0;
  const hideChip = () => { chip?.remove(); chip = null; chipFor = null; };
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

  const requestFill = async (pw) => {
    const begin = await send("request_fill", { origin });
    if (!begin?.ok || begin.none) return;
    const id = begin.id;
    let res = null;
    for (let i = 0; i < 240; i++) {
      await sleep(500);
      const s = await send("request_result", { id });
      if (!s?.pending) { res = s; break; }
    }
    if (!res?.ok) return;
    suppressUntil = Date.now() + 3000;
    lastReq = Date.now();
    lastPw = pw;
    let u = userField(pw);
    if (u) setVal(u, res.username || "");
    await sleep(80);
    const livePw = (pw && pw.isConnected ? pw : null)
      || (u?.form && u.form.querySelector('input[type="password"]'))
      || findPassword(u?.form || document)
      || pw;
    setVal(livePw, res.password || "");
    hideChip();
  };

  const showChip = (pw) => {
    if (chip && chipFor === pw && chip.isConnected) return;
    hideChip();
    const r = pw.getBoundingClientRect();
    const b = document.createElement("button");
    b.textContent = "Xybor";
    b.type = "button";
    Object.assign(b.style, {
      position: "fixed", left: Math.max(4, r.right - 64) + "px", top: (r.top - 28) + "px",
      zIndex: "2147483646", cursor: "pointer", border: "0", borderRadius: "9px",
      padding: "3px 9px", font: "600 11px Segoe UI, sans-serif",
      background: "#2BE4EA", color: "#101214", boxShadow: "0 3px 12px rgba(0,0,0,.35)"
    });
    b.addEventListener("mousedown", (e) => e.preventDefault());
    b.onclick = () => { lastReq = Date.now(); requestFill(pw); };
    document.documentElement.appendChild(b);
    chip = b; chipFor = pw;
  };

  const maybeRequest = (el) => {
    const pw = passwordFor(el);
    if (!pw) { hideChip(); return; }
    if (Date.now() < suppressUntil) return;
    showChip(pw);
    const now = Date.now();
    if (pw !== lastPw || now - lastReq > 1500) {
      lastPw = pw;
      lastReq = now;
      requestFill(pw);
    }
  };

  document.addEventListener("focusin", (e) => {
    const el = eventInput(e);
    if (el) maybeRequest(el); else hideChip();
  });
  document.addEventListener("mousedown", (e) => {
    const el = eventInput(e);
    if (el) maybeRequest(el);
  }, true);
  document.addEventListener("scroll", hideChip, true);

  document.addEventListener("submit", (e) => {
    const form = e.target;
    if (!(form instanceof HTMLFormElement)) return;
    const pw = findPassword(form);
    if (pw) setTimeout(() => offerSave(pw), 0);
  }, true);
  document.addEventListener("click", (e) => {
    const btn = e.target instanceof Element ? e.target.closest('button, input[type="submit"], [role="button"]') : null;
    if (!btn) return;
    const form = btn.closest("form") || document;
    const pw = findPassword(form);
    if (pw && pw.value) setTimeout(() => offerSave(pw), 250);
  }, true);

  // ---- Xybor Island video mini-player ---------------------------------------
  // Any HTML5 video (YouTube, Netflix, Disney+, Prime Video, Twitch, etc.) can
  // flow out of the Xybor Island when the user leaves its tab/window. A hidden
  // Document Picture-in-Picture window is armed on the first play gesture, so
  // switching away can activate it without needing a second user gesture.
  const islandDocPiP = (() => {
    try { return globalThis.documentPictureInPicture || null; } catch { return null; }
  })();
  let islandWindow = null;
  let islandArmed = false;
  let islandActive = false;
  let islandOpening = false;
  let islandVideo = null;
  let islandSaved = null;
  let islandClosedByUser = false;
  let islandSuppressUntil = 0;
  let islandPendingLeave = false;
  let islandPill = null;
  let islandListeners = [];

  const islandPick = (playingOnly) => {
    const all = [...document.querySelectorAll("video")].filter((v) => v.isConnected);
    if (!all.length) return null;
    const playing = all.find((v) => !v.paused && !v.ended && v.readyState >= 1);
    if (playingOnly && playing) return playing;
    if (playing) return playing;
    const withMedia = all.filter((v) => v.readyState >= 1 || v.currentSrc || v.src);
    const shown = withMedia.filter((v) => {
      const r = v.getBoundingClientRect();
      return r.width > 120 && r.height > 70 && r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth;
    });
    shown.sort((a, b) => {
      const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
      return rb.width * rb.height - ra.width * ra.height;
    });
    return shown[0] || withMedia[0] || all[0] || null;
  };

  const islandOwnUi = (e) => {
    const path = e.composedPath ? e.composedPath() : [];
    return path.some((n) => n instanceof Element && n.id === "xybor-island-pill-host");
  };

  const islandRemovePill = () => {
    try { islandPill?.remove(); } catch {}
    islandPill = null;
  };

  const islandShowPill = (video) => {
    if (islandWindow) return;
    if (islandPill && islandPill.isConnected) { islandPill._xyborVideo = video; return; }
    const host = document.createElement("div");
    host.id = "xybor-island-pill-host";
    host.style.cssText = "all:initial;position:fixed;right:16px;bottom:16px;z-index:2147483647;pointer-events:auto;";
    const root = host.attachShadow({ mode: "open" });
    root.innerHTML = `<style>
      *{box-sizing:border-box}
      button{display:flex;align-items:center;gap:9px;padding:7px 13px 7px 8px;border:1px solid rgba(255,255,255,.16);border-radius:999px;background:rgba(9,10,14,.92);color:#f4f5f7;font:600 12px/1 "Segoe UI",system-ui,sans-serif;cursor:pointer;box-shadow:0 10px 30px rgba(0,0,0,.45);backdrop-filter:blur(14px);transition:transform .15s,background .15s}
      button:hover{background:rgba(20,23,31,.98);transform:translateY(-1px)}
      button:active{transform:translateY(0) scale(.98)}
      .bar{width:38px;height:16px;border-radius:8px;background:#050609;border:1px solid rgba(255,255,255,.14);display:flex;align-items:center;justify-content:flex-end;padding-right:5px}
      .dot{width:6px;height:6px;border-radius:50%;background:#2be4ea;box-shadow:0 0 9px #2be4ea}
      .play{color:#2be4ea;font-size:9px}
    </style><button type="button" id="xyb-open" title="Open the video in the Xybor Island mini-player"><span class="bar"><span class="play">▶</span><span class="dot"></span></span><span>Open Xybor Island</span></button>`;
    host._xyborVideo = video;
    root.getElementById("xyb-open").addEventListener("click", (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      const v = host._xyborVideo && host._xyborVideo.isConnected ? host._xyborVideo : islandPick(true) || islandPick(false);
      if (v) {
        islandClosedByUser = false;
        islandSuppressUntil = 0;
        islandShow(v);
      }
    });
    document.documentElement.appendChild(host);
    islandPill = host;
  };

  const islandTime = (t) => {
    if (!Number.isFinite(t) || t < 0) return "LIVE";
    t = Math.floor(t);
    const h = Math.floor(t / 3600), m = Math.floor((t % 3600) / 60), s = t % 60;
    const ss = String(s).padStart(2, "0");
    return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
  };

  const islandCleanup = () => {
    for (const [target, type, fn] of islandListeners) {
      try { target.removeEventListener(type, fn); } catch {}
    }
    islandListeners = [];
  };

  const islandRestoreVideo = () => {
    const video = islandVideo;
    const saved = islandSaved;
    islandActive = false;
    islandVideo = null;
    islandSaved = null;
    islandCleanup();
    if (!video || !saved) return;
    try {
      if (saved.parent && saved.parent.isConnected) {
        if (saved.next && saved.next.parentNode === saved.parent) saved.parent.insertBefore(video, saved.next);
        else saved.parent.appendChild(video);
      }
      if (saved.style === null) video.removeAttribute("style");
      else video.setAttribute("style", saved.style);
      if (saved.className === null) video.removeAttribute("class");
      else video.setAttribute("class", saved.className);
      video.controls = saved.controls;
      if (saved.wasPlaying) {
        const p = video.play();
        if (p && p.catch) p.catch(() => {});
      }
    } catch {}
  };

  const islandHideWindow = () => {
    if (islandWindow) send("video_hide", {});
  };

  const islandDismiss = () => {
    islandClosedByUser = true;
    islandSuppressUntil = Date.now() + 4000;
    islandRestoreVideo();
    islandHideWindow();
  };

  const islandArm = async () => {
    if (islandWindow || islandOpening || !islandDocPiP) return islandWindow;
    islandOpening = true;
    islandSuppressUntil = Date.now() + 1200;
    let win = null;
    try {
      win = await islandDocPiP.requestWindow({ width: 480, height: 300 });
    } catch {
      islandOpening = false;
      return null;
    }
    if (!win || !win.document || !win.document.body) {
      islandOpening = false;
      try { win?.close(); } catch {}
      return null;
    }
    islandWindow = win;
    islandArmed = true;
    islandOpening = false;
    try {
      win.document.title = "Xybor Island";
      win.document.body.style.cssText = "margin:0;background:#050608;overflow:hidden;color:#f4f5f7;font-family:Segoe UI,system-ui,sans-serif";
      win.document.body.innerHTML = `<div style="display:flex;align-items:center;justify-content:center;height:100%;gap:8px"><span style="width:34px;height:15px;border-radius:8px;background:#020304;border:1px solid rgba(255,255,255,.16);display:flex;align-items:center;justify-content:flex-end;padding-right:5px"><span style="width:5px;height:5px;border-radius:50%;background:#2be4ea;box-shadow:0 0 8px #2be4ea"></span></span><span style="font-size:12px;color:#8f96a6">Xybor</span></div>`;
    } catch {}
    win.addEventListener("pagehide", () => {
      if (islandActive) {
        islandSuppressUntil = Date.now() + 1200;
        islandRestoreVideo();
      }
      islandWindow = null;
      islandArmed = false;
      islandActive = false;
      islandOpening = false;
      islandRemovePill();
      send("video_close", {});
    }, { once: true });
    // Ask Xybor to hide the freshly created Document PiP window immediately;
    // keep it alive and ready behind the dynamic island until the tab is left.
    send("video_arm", {
      outerWidth: win.outerWidth,
      outerHeight: win.outerHeight,
      innerWidth: win.innerWidth,
      innerHeight: win.innerHeight,
    });
    if (islandPendingLeave) {
      islandPendingLeave = false;
      if (document.visibilityState === "hidden") setTimeout(islandMaybeLeave, 1350);
    }
    return win;
  };

  const islandBuild = (win, video, saved) => {
    islandCleanup();
    const doc = win.document;
    doc.title = "Xybor Island";
    doc.head.innerHTML = `<style>
      :root{color-scheme:dark}
      *{box-sizing:border-box}
      html,body{margin:0;width:100%;height:100%;overflow:hidden;background:#050608;font-family:"Segoe UI",system-ui,sans-serif;color:#f4f5f7}
      #xy-island{position:fixed;inset:0;display:flex;flex-direction:column;background:radial-gradient(500px 240px at 50% -10%,#1d2b3a 0%,#0b0c11 58%,#050608 100%);border-radius:18px;overflow:hidden}
      #xy-bar{height:38px;display:flex;align-items:center;gap:8px;padding:0 8px;background:rgba(6,7,10,.72);border-bottom:1px solid rgba(255,255,255,.08);flex:0 0 auto;user-select:none}
      #xy-drag{width:32px;height:26px;border:1px solid rgba(255,255,255,.16);border-radius:9px;background:rgba(255,255,255,.06);color:#2be4ea;font:700 13px/1 "Segoe UI Symbol","Segoe UI",sans-serif;cursor:grab;flex:0 0 auto;display:inline-flex;align-items:center;justify-content:center;padding:0}
      #xy-drag:hover{background:rgba(43,228,234,.18);border-color:rgba(43,228,234,.4)}
      #xy-drag:active{cursor:grabbing;background:rgba(43,228,234,.28)}
      .xy-pill{width:40px;height:18px;border-radius:9px;background:#020304;border:1px solid rgba(255,255,255,.16);display:flex;align-items:center;justify-content:flex-end;padding-right:6px;flex:0 0 auto}
      .xy-dot{width:6px;height:6px;border-radius:50%;background:#2be4ea;box-shadow:0 0 10px #2be4ea}
      .xy-brand{font-size:12px;font-weight:700;letter-spacing:.2px;color:#f4f5f7;flex:0 0 auto}
      #xy-title{font-size:11.5px;color:#8f96a6;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;flex:1 1 auto;min-width:0}
      #xy-close{width:28px;height:28px;border:0;border-radius:50%;background:transparent;color:#aab1c0;font-size:14px;cursor:pointer;flex:0 0 auto}
      #xy-close:hover{background:rgba(255,255,255,.1);color:#fff}
      #xy-stage{position:relative;flex:1 1 auto;min-height:0;background:#000;display:flex;align-items:center;justify-content:center}
      #xy-slot{position:absolute;inset:0;display:flex;align-items:center;justify-content:center;background:#000}
      #xy-controls{position:absolute;left:0;right:0;bottom:0;z-index:2;display:flex;align-items:center;gap:8px;padding:24px 10px 8px;background:linear-gradient(transparent,rgba(0,0,0,.86));opacity:0;transition:opacity .16s}
      #xy-island:hover #xy-controls,#xy-controls:focus-within{opacity:1}
      .xy-btn{width:30px;height:30px;border:0;border-radius:50%;background:rgba(255,255,255,.12);color:#fff;font:600 11px/1 "Segoe UI",sans-serif;cursor:pointer;display:inline-flex;align-items:center;justify-content:center;flex:0 0 auto}
      .xy-btn:hover{background:rgba(43,228,234,.25);color:#2be4ea}
      #xy-time,#xy-dur{font:500 10.5px/1 "Segoe UI",sans-serif;color:#dfe3ea;min-width:34px;text-align:center;flex:0 0 auto}
      #xy-seek{flex:1 1 auto;min-width:30px;accent-color:#2be4ea;cursor:pointer}
      #xy-cover{position:absolute;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:10px;color:#8f96a6;font-size:12px;pointer-events:none;opacity:0;transition:opacity .2s}
      #xy-cover.show{opacity:1}
      #xy-resize{position:absolute;right:6px;bottom:6px;z-index:5;width:20px;height:20px;border:0;border-radius:6px;background:rgba(5,6,8,.72);color:#2be4ea;font:700 12px/1 "Segoe UI Symbol","Segoe UI",sans-serif;cursor:nwse-resize;display:flex;align-items:center;justify-content:center;padding:0;opacity:.7}
      #xy-resize:hover{opacity:1;background:rgba(43,228,234,.22)}
      .xy-big{width:48px;height:18px;border-radius:9px;border:1px solid rgba(255,255,255,.16);background:#050609;display:flex;align-items:center;justify-content:flex-end;padding-right:6px}
      .xy-big i{display:block;width:6px;height:6px;border-radius:50%;background:#2be4ea;box-shadow:0 0 10px #2be4ea}
    </style>`;
    doc.body.style.cssText = "";
    doc.body.innerHTML = `<div id="xy-island">
      <div id="xy-bar">
        <button id="xy-drag" type="button" title="Drag mini-player" aria-label="Drag mini-player">⠿</button>
        <span class="xy-pill"><span class="xy-dot"></span></span>
        <span class="xy-brand">Xybor</span>
        <span id="xy-title"></span>
        <button id="xy-close" type="button" title="Close mini-player" aria-label="Close mini-player">✕</button>
      </div>
      <div id="xy-stage">
        <div id="xy-slot"></div>
        <div id="xy-cover"><span class="xy-big"><i></i></span><span>Loading video…</span></div>
        <div id="xy-controls">
          <button id="xy-play" class="xy-btn" type="button" title="Play/Pause" aria-label="Pause">❙❙</button>
          <button id="xy-mute" class="xy-btn" type="button" title="Mute" aria-label="Mute">🔊</button>
          <span id="xy-time">0:00</span>
          <input id="xy-seek" type="range" min="0" max="1000" step="1" value="0" aria-label="Seek">
          <span id="xy-dur">0:00</span>
        </div>
        <button id="xy-resize" type="button" title="Resize mini-player" aria-label="Resize mini-player">◢</button>
      </div>
    </div>`;

    const $ = (id) => doc.getElementById(id);
    const title = (saved.title || "").replace(/\s*[-–—|]\s*(YouTube|Netflix|Disney\+|Prime Video|Hulu|Max|Twitch|Vimeo|Facebook|Instagram).*$/i, "").trim();
    $("xy-title").textContent = title || location.hostname.replace(/^www\./, "");

    const stage = $("xy-stage");
    const slot = $("xy-slot");
    const playBtn = $("xy-play");
    const muteBtn = $("xy-mute");
    const seek = $("xy-seek");
    const time = $("xy-time");
    const dur = $("xy-dur");
    const cover = $("xy-cover");
    const closeBtn = $("xy-close");
    const dragBtn = $("xy-drag");
    const resizeBtn = $("xy-resize");

    const on = (target, type, fn) => {
      target.addEventListener(type, fn);
      islandListeners.push([target, type, fn]);
    };
    let dragging = false;
    const updatePlay = () => {
      const paused = video.paused || video.ended;
      playBtn.textContent = paused ? "▶" : "❙❙";
      playBtn.title = paused ? "Play" : "Pause";
      playBtn.setAttribute("aria-label", paused ? "Play" : "Pause");
    };
    const updateMute = () => {
      const silent = video.muted || video.volume === 0;
      muteBtn.textContent = silent ? "🔇" : "🔊";
      muteBtn.title = silent ? "Unmute" : "Mute";
      muteBtn.setAttribute("aria-label", silent ? "Unmute" : "Mute");
    };
    const updateTime = () => {
      const d = video.duration;
      const live = !Number.isFinite(d) || d <= 0;
      dur.textContent = live ? "LIVE" : islandTime(d);
      if (!dragging) {
        const cur = Number.isFinite(video.currentTime) ? video.currentTime : 0;
        time.textContent = islandTime(cur);
        seek.value = live ? "0" : String(Math.max(0, Math.min(1000, Math.round((cur / d) * 1000))));
        seek.disabled = live;
      }
    };

    on(video, "play", updatePlay);
    on(video, "playing", updatePlay);
    on(video, "pause", updatePlay);
    on(video, "ended", updatePlay);
    on(video, "volumechange", updateMute);
    on(video, "loadedmetadata", updateTime);
    on(video, "durationchange", updateTime);
    on(video, "timeupdate", updateTime);
    on(video, "canplay", () => cover.classList.remove("show"));
    on(video, "waiting", () => cover.classList.add("show"));
    on(video, "error", () => cover.classList.add("show"));

    on(playBtn, "click", (ev) => {
      ev.stopPropagation();
      if (video.paused || video.ended) {
        const p = video.play();
        if (p && p.catch) p.catch(() => {});
      } else video.pause();
    });
    on(muteBtn, "click", (ev) => {
      ev.stopPropagation();
      video.muted = !video.muted;
    });
    on(seek, "pointerdown", () => { dragging = true; });
    on(seek, "input", () => {
      if (!Number.isFinite(video.duration) || video.duration <= 0) return;
      const t = (Number(seek.value) / 1000) * video.duration;
      time.textContent = islandTime(t);
      video.currentTime = t;
    });
    on(seek, "change", () => { dragging = false; });
    on(seek, "pointerup", () => { dragging = false; });
    on(dragBtn, "pointerdown", (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      try { dragBtn.setPointerCapture(ev.pointerId); } catch {}
      send("video_drag", {});
    });
    on(resizeBtn, "pointerdown", (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      try { resizeBtn.setPointerCapture(ev.pointerId); } catch {}
      send("video_resize", {});
    });
    on(closeBtn, "click", (ev) => {
      ev.stopPropagation();
      islandDismiss();
    });
    on(stage, "dblclick", (ev) => {
      ev.preventDefault();
      if (doc.fullscreenElement) doc.exitFullscreen().catch(() => {});
      else doc.documentElement.requestFullscreen().catch(() => {});
    });
    on(stage, "click", (ev) => {
      if (ev.target === stage || ev.target === slot || ev.target === video) {
        if (video.paused || video.ended) {
          const p = video.play();
          if (p && p.catch) p.catch(() => {});
        } else video.pause();
      }
    });

    slot.appendChild(video);
    video.controls = false;
    video.style.cssText = "width:100%;height:100%;object-fit:contain;background:#000;display:block;";
    updatePlay();
    updateMute();
    updateTime();
    if (!video.paused) cover.classList.remove("show"); else cover.classList.add("show");
  };

  const islandShow = async (video) => {
    if (!video || !video.isConnected || islandActive) return false;
    islandRemovePill();
    let win = islandWindow;
    if (!win) win = await islandArm();
    if (!win) {
      islandShowPill(video);
      return false;
    }
    if (!video.isConnected) return false;
    const saved = {
      parent: video.parentNode,
      next: video.nextSibling,
      style: video.getAttribute("style"),
      className: video.getAttribute("class"),
      controls: video.controls,
      wasPlaying: !video.paused && !video.ended,
      title: document.title,
    };
    islandActive = true;
    islandVideo = video;
    islandSaved = saved;
    try {
      islandBuild(win, video, saved);
      if (saved.wasPlaying) {
        const p = video.play();
        if (p && p.catch) p.catch(() => {});
      }
      setTimeout(() => {
        if (islandWindow === win && islandActive) {
          send("video_open", {
            outerWidth: win.outerWidth,
            outerHeight: win.outerHeight,
            innerWidth: win.innerWidth,
            innerHeight: win.innerHeight,
          });
        }
      }, 35);
    } catch {
      islandRestoreVideo();
      islandShowPill(video);
      return false;
    }
    return true;
  };

  const islandMaybeLeave = () => {
    const left = document.visibilityState === "hidden" || !document.hasFocus();
    if (!left || islandActive || islandOpening || islandClosedByUser) return;
    if (Date.now() < islandSuppressUntil) {
      if (document.visibilityState === "hidden") islandPendingLeave = true;
      return;
    }
    const v = islandPick(true) || islandPick(false);
    if (!v || v.paused || v.ended) return;
    islandPendingLeave = false;
    islandShow(v);
  };

  const islandMaybeReturn = () => {
    if (document.visibilityState === "hidden" || !document.hasFocus()) return;
    islandClosedByUser = false;
    islandPendingLeave = false;
    if (islandActive) {
      islandSuppressUntil = Date.now() + 1200;
      islandRestoreVideo();
      islandHideWindow();
    } else if (islandWindow) {
      islandHideWindow();
    }
  };

  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") setTimeout(islandMaybeLeave, 120);
    else setTimeout(islandMaybeReturn, 80);
  });
  window.addEventListener("blur", () => setTimeout(islandMaybeLeave, 160));
  window.addEventListener("focus", () => setTimeout(islandMaybeReturn, 80));

  // Arm the hidden Document PiP window on the first play gesture. No floating
  // player appears here: it stays hidden until the user leaves this tab/window.
  let islandPointerPaused = true;
  const islandTryArm = () => {
    if (islandWindow || islandOpening || !islandDocPiP) return;
    if (navigator.userActivation && !navigator.userActivation.isActive) return;
    islandArm();
  };
  document.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || islandOwnUi(e)) return;
    const v = islandPick(false);
    islandPointerPaused = !v || v.paused || v.ended;
    if (v && !v.paused && !v.ended) islandTryArm();
  }, true);
  document.addEventListener("click", (e) => {
    if (e.button !== 0 || islandOwnUi(e) || !islandPointerPaused) return;
    islandPointerPaused = false;
    setTimeout(() => {
      if (islandWindow || islandOpening) return;
      const v = islandPick(true);
      if (!v || v.paused || v.ended) return;
      const r = v.getBoundingClientRect();
      if (r.width < 160 || r.height < 90) return;
      islandTryArm();
    }, 300);
  }, true);
  document.addEventListener("play", (e) => {
    const v = e.target;
    if (!(v instanceof HTMLVideoElement)) return;
    if (islandWindow || islandOpening) return;
    setTimeout(() => {
      if (!v.isConnected || v.paused || v.ended || islandWindow || islandOpening) return;
      const r = v.getBoundingClientRect();
      if (r.width < 160 || r.height < 90) return;
      islandTryArm();
    }, 160);
  }, true);
  document.addEventListener("keydown", () => {
    if (islandWindow || islandOpening) return;
    const v = islandPick(true);
    if (v && !v.paused && !v.ended) islandTryArm();
  }, true);

  try {
    ext.runtime.onMessage.addListener((msg) => {
      if (!msg || msg.action !== "xybor_toggle_island") return;
      if (islandActive) {
        islandSuppressUntil = Date.now() + 3000;
        islandClosedByUser = true;
        islandRestoreVideo();
        islandHideWindow();
        return;
      }
      const v = islandPick(true) || islandPick(false);
      if (v) {
        islandClosedByUser = false;
        islandSuppressUntil = 0;
        islandShow(v);
      }
    });
  } catch {}
})();
