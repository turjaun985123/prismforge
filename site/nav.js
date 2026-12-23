// PrismForge site chrome: collapsible nav, docs contents toggle,
// and scroll containers for wide tables. No dependencies.
(function () {
  var menuBtn = document.querySelector(".menu-btn");
  var navLinks = document.getElementById("nav-links");
  if (menuBtn && navLinks) {
    var setOpen = function (open) {
      navLinks.classList.toggle("open", open);
      menuBtn.setAttribute("aria-expanded", String(open));
      menuBtn.setAttribute("aria-label", open ? "Close menu" : "Open menu");
    };
    menuBtn.addEventListener("click", function () {
      setOpen(!navLinks.classList.contains("open"));
    });
    navLinks.addEventListener("click", function (event) {
      if (event.target.closest("a")) setOpen(false);
    });
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && navLinks.classList.contains("open")) {
        setOpen(false);
        menuBtn.focus();
      }
    });
    // Crossing back to the desktop layout resets the collapsed state.
    window.matchMedia("(min-width: 1101px)").addEventListener("change", function (event) {
      if (event.matches) setOpen(false);
    });
  }

  var toc = document.querySelector(".toc");
  var tocToggle = document.querySelector(".toc-toggle");
  if (toc && tocToggle) {
    tocToggle.addEventListener("click", function () {
      var open = toc.classList.toggle("open");
      tocToggle.setAttribute("aria-expanded", String(open));
    });
    toc.addEventListener("click", function (event) {
      if (event.target.closest(".toc-links a")) {
        toc.classList.remove("open");
        tocToggle.setAttribute("aria-expanded", "false");
      }
    });
  }

  // Wide reference tables scroll inside their own container instead of
  // widening the page on phones.
  for (var table of document.querySelectorAll(".docs-body table")) {
    if (table.parentElement.classList.contains("table-scroll")) continue;
    var wrap = document.createElement("div");
    wrap.className = "table-scroll";
    wrap.setAttribute("tabindex", "0");
    wrap.setAttribute("role", "region");
    wrap.setAttribute("aria-label", "Scrollable table");
    table.parentElement.insertBefore(wrap, table);
    wrap.appendChild(table);
  }
})();
