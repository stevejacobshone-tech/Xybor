const API = "http://127.0.0.1:51974/";
const ext = globalThis.browser || globalThis.chrome;

chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  fetch(API + msg.action, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Xybor-Token": "xybor-pw-v1"
    },
    // The Xybor API expects the action inside the JSON body too.
    body: JSON.stringify({ action: msg.action, ...(msg.payload || {}) })
  })
    .then((r) => r.json())
    .then((j) => sendResponse(j))
    .catch((e) => sendResponse({ ok: false, error: "Xybor is not running (" + String(e) + ")" }));
  return true;
});

// Toolbar click on the extension icon: open/close the Xybor Island video mini-player.
try {
  if (ext.action && ext.action.onClicked) {
    ext.action.onClicked.addListener((tab) => {
      if (!tab || tab.id == null) return;
      try {
        const pending = ext.tabs.sendMessage(tab.id, { action: "xybor_toggle_island" }, { frameId: 0 });
        if (pending && pending.catch) pending.catch(() => {});
      } catch {}
    });
  }
} catch {}
