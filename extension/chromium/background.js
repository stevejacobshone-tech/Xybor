const API = "http://127.0.0.1:51974/";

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
