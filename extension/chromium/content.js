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
})();
