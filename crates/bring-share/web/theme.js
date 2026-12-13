// Applies the saved theme before the first paint (no flash of the wrong
// theme). "system" follows the OS light/dark setting.
(function () {
  var mq = window.matchMedia("(prefers-color-scheme: dark)");
  function saved() {
    try { return localStorage.getItem("bm-share-theme") || "system"; } catch (e) { return "system"; }
  }
  function apply(choice) {
    var t = choice === "system" ? (mq.matches ? "dark" : "light") : choice;
    document.documentElement.setAttribute("data-tm-theme", t);
  }
  apply(saved());
  mq.addEventListener("change", function () { if (saved() === "system") apply("system"); });
  window.bmTheme = {
    get: saved,
    set: function (choice) {
      try { localStorage.setItem("bm-share-theme", choice); } catch (e) {}
      var root = document.documentElement;
      root.classList.add("tm-theme-switching");
      apply(choice);
      requestAnimationFrame(function () { requestAnimationFrame(function () { root.classList.remove("tm-theme-switching"); }); });
    },
  };
})();
