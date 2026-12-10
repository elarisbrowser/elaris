// Runs in the extension's isolated world. The page cannot see `extSecret`, and this script cannot see the page's
// `pageGlobal`, but both see and change the same DOM.
window.extSecret = "secret";
document.getElementById("target").textContent = "changed by extension";
document.documentElement.dataset.extSaw = typeof pageGlobal;

// Stays active until the extension is disabled or removed.
let ticks = 0;
setInterval(() => {
    document.documentElement.dataset.tick = String(++ticks);
}, 50);
