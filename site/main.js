const $ = selector => document.querySelector(selector);
const tabs = [...document.querySelectorAll("[data-shot]")];
const labels = document.querySelectorAll("body [data-tr]");
for (const el of labels) el.dataset.en = el.textContent;
const description = $('meta[name="description"]');
description.dataset.en = description.content;
let english = new URLSearchParams(location.search).get("lang") !== "tr";
let shot = "graph";
let dark = true;

function updateShot() {
  tabs.forEach(tab => tab.setAttribute("aria-pressed", String(shot === tab.dataset.shot)));
  const classic = shot === "classic";
  $("#theme").disabled = classic;
  $("#theme use").setAttribute("href", dark || classic ? "#sun" : "#moon");
  $("#theme").ariaLabel = classic ? (english ? "Classic preview is dark only" : "Klasik önizleme yalnızca koyu temada") :
    dark ? (english ? "Light theme" : "Açık tema") : (english ? "Dark theme" : "Koyu tema");
  $("#theme").title = $("#theme").ariaLabel;
  const img = $("#shot img");
  img.src = "./" + (classic ? "graph-classic" : shot + (dark ? "-dark" : "-light")) + ".png";
  img.alt = "Atlas API · " + tabs.find(tab => tab.dataset.shot === shot).textContent.trim();
}
tabs.forEach(tab => tab.onclick = () => { shot = tab.dataset.shot; updateShot(); });
$("#theme").onclick = () => { dark = !dark; updateShot(); };
const dialog = $("dialog");
$("#expand").onclick = $("#shot").onclick = () => {
  $("dialog img").src = $("#shot img").src;
  $("dialog img").alt = $("#shot img").alt;
  dialog.showModal();
  dialog.scrollLeft = 0;
};
$("#close").onclick = () => dialog.close();
dialog.onclick = e => { if (e.target === dialog) dialog.close(); };

function language() {
  const lang = english ? "en" : "tr";
  document.documentElement.lang = lang;
  labels.forEach(el => el.textContent = el.dataset[lang]);
  description.content = description.dataset[lang];
  $("#language").textContent = english ? "TR" : "EN";
  $("#language").ariaLabel = english ? "Türkçeye geç" : "Switch to English";
  $(".brand").href = english ? "./index.html" : "./index.html?lang=tr";
  document.title = "GitCachalot — " + $("h1").textContent;
  $("#expand").ariaLabel = $("#shot").ariaLabel = english ? "Enlarge preview" : "Büyüt";
  $("#close").ariaLabel = english ? "Close" : "Kapat";
  updateShot();
}
$("#language").onclick = () => {
  english = !english;
  if (location.protocol !== "file:") {
    const url = new URL(location.href);
    if (english) url.searchParams.delete("lang");
    else url.searchParams.set("lang", "tr");
    history.replaceState(null, "", url);
  }
  language();
};
language();
