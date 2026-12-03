"use strict";

(function customizeTitle() {
  const container = document.querySelector(".menu-title");

  if (container) {
    const link = document.createElement("a");
    link.href = "/";
    link.append(...container.childNodes);
    container.appendChild(link);
  }
})();
