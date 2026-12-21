import { Repo, layout, fold, valid } from "./repo.js";

const $ = s => document.querySelector(s), $$ = s => [...document.querySelectorAll(s)];
const root = document.documentElement;
const esc = s => String(s).replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const icon = name => `<svg aria-hidden="true"><use href="#${name}"/></svg>`;
const still = matchMedia("(prefers-reduced-motion: reduce)");
const clamp = (v, m) => Math.max(-m, Math.min(m, v));
const EASE = "cubic-bezier(.16,1,.3,1)";
const labels = $$("body [data-tr]");
for (const el of labels) el.dataset.en = el.textContent;
const description = $('meta[name="description"]');
description.dataset.en = description.content;

let english = new URLSearchParams(location.search).get("lang") !== "tr";
const t = (en, tr) => english ? en : tr;

const repo = new Repo();
const YOU = "Ada Example";

/* One line of feedback per section, kept in both languages. */
const said = {};
const say = (where, en, tr, bad) => { said[where] = { en, tr, bad }; };
const errors = {
  current: ["Already up to date", "Zaten güncel"],
  remote: ["This branch is not on the remote yet", "Bu branch henüz remote’ta yok"],
  rejected: ["Push rejected: pull first, the remote is ahead", "Push reddedildi: remote ileride, önce pull yap"],
  clean: ["Nothing to stash", "Stash’lenecek değişiklik yok"],
  empty: ["No stash to pop", "Pop edilecek stash yok"],
  dirty: ["Commit or stash your changes first", "Önce değişikliklerini commit’le ya da stash’le"],
  plan: ["Keep at least one commit, and start with a pick", "En az bir commit kalmalı ve ilki pick olmalı"],
};
function report(where, r, en, tr) {
  if (r?.error) say(where, ...errors[r.error], true);
  else if (r?.conflict) {
    say(where, "Stopped at two conflicts. Solve them further down.", "İki conflict’te durdu. Aşağıda çözebilirsin.", true);
    choice = [null, null];
    $("#conflicts").scrollIntoView();
  } else say(where, en, tr);
  render();
}

/* Redraw, then let every [data-f] element travel from where it was. `lift` is how far it leaves the slab on the way. */
function travel(world, draw, lift = 0) {
  const place = el => {
    let x = 0, y = 0;
    for (let at = el; at && at !== world; at = at.offsetParent) { x += at.offsetLeft; y += at.offsetTop; }
    return { x, y, tf: getComputedStyle(el).transform };
  };
  const old = new Map([...world.querySelectorAll("[data-f]")].map(el => [el.dataset.f, place(el)]));
  draw();
  if (!old.size || still.matches) return;
  for (const el of world.querySelectorAll("[data-f]")) {
    const a = old.get(el.dataset.f) ?? old.get(el.dataset.from), b = place(el);
    const own = b.tf === "none" ? "" : b.tf;
    if (!a) { el.animate([{ opacity: 0, transform: `translateZ(160px) ${own}` }, { opacity: 1, transform: own || "none" }], { duration: 600, easing: EASE }); continue; }
    const was = a.tf === "none" ? "" : a.tf, dx = a.x - b.x, dy = a.y - b.y;
    if (!dx && !dy && was === own) continue;
    const frames = [{ transform: `translate3d(${dx}px,${dy}px,0) ${was}` }, { transform: own || "none" }];
    if (lift) frames.splice(1, 0, { transform: `translate3d(${dx * .45}px,${dy * .5}px,${lift}px) ${own}`, offset: .45 });
    el.animate(frames, { duration: lift ? 750 : 600, easing: EASE });
  }
}

/* Graph. */
const ROW = 40, LANE = 26, X = 18, SHOWN = 12;
const x = c => X + c * LANE;
const chip = (name, lane, far) => far
  ? `<span class="chip far">${icon("cloud")}origin/${esc(name)}</span>`
  : `<button type="button" class="chip l${lane % 10}" data-branch="${esc(name)}" data-k="b-${esc(name)}"${name === repo.s.head ? ' aria-current="true"' : ""}>${icon(name === repo.s.head ? "check" : "branch")}${esc(name)}</button>`;
function drawLog() {
  const list = repo.log();
  if (repo.s.wip) list.unshift({ id: "wip", parents: [repo.s.local[repo.s.head]], msg: t("Uncommitted changes", "Commit’lenmemiş değişiklikler"), by: "" });
  const rows = layout(list).slice(0, SHOWN), W = X * 2 + LANE * Math.max(...rows.flatMap(r => [r.col, ...r.pass, ...r.outgoing]));
  let lines = "", dots = "";
  rows.forEach((r, i) => {
    const y = i * ROW + ROW / 2, top = i * ROW, end = top + ROW, cx = x(r.col), wip = list[i].id === "wip";
    const path = (k, d) => { lines += `<path class="s${k % 10}${wip ? " dash" : ""}" d="${d}"/>`; };
    r.pass.forEach(k => path(k, `M${x(k)} ${top}V${end}`));
    r.incoming.forEach(k => path(k, k === r.col ? `M${cx} ${top}V${y}` : `M${x(k)} ${top}Q${x(k)} ${y} ${cx} ${y}`));
    r.outgoing.forEach(k => path(k, k === r.col ? `M${cx} ${y}V${end}` : `M${cx} ${y}Q${x(k)} ${y} ${x(k)} ${end}`));
    dots += `<circle class="l${r.col % 10}${list[i].parents.length > 1 ? " full" : ""}${wip ? " dash" : ""}" cx="${cx}" cy="${y}" r="${list[i].parents.length > 1 ? 9 : 7}"/>`;
  });
  const size = `width="${W}" height="${rows.length * ROW}" aria-hidden="true"`;
  $("#log").innerHTML = `<div class="slab rows left"><svg class="lanes shadow" ${size}>${lines}${dots}</svg><svg class="lanes" ${size}>${lines}${dots}</svg><ol>${rows.map((r, i) => {
    const c = list[i];
    const here = Object.keys(repo.s.local).filter(b => repo.s.local[b] === c.id).sort((a, b) => (b === repo.s.head) - (a === repo.s.head));
    const far = Object.keys(repo.remote).filter(b => repo.remote[b] === c.id && repo.s.local[b] !== c.id);
    return `<li data-f="c-${c.id}">${here.map(b => chip(b, r.col)).join("")}${far.map(b => chip(b, r.col, true)).join("")}<span class="msg">${esc(c.msg)}</span><span class="by">${esc(c.by)}</span><code>${c.id === "wip" ? "" : c.id}</code></li>`;
  }).join("")}</ol></div>`;
  for (const svg of $$("#log .lanes")) { svg.style.setProperty("width", W + "px"); svg.style.setProperty("height", rows.length * ROW + "px"); }
  $("#log ol").style.setProperty("margin-inline-start", W + 12 + "px");
  const off = { undo: !repo.done.length, redo: !repo.undone.length, stash: !repo.s.wip, pop: !repo.s.stash.length };
  for (const b of $$(".key")) b.disabled = !!off[b.dataset.do];
}

/* Stage. */
const work = [
  [" ", "async function nearby(point) {"],
  ["-", "  const radius = 500;"],
  ["+", "  const radius = point.radius;"],
  [" ", "  const hits = await find(radius);"],
  ["+", '  console.log("hits", hits);'],
  ["+", "  hits.sort(byDistance);"],
  [" ", "  return hits.slice(0, 50);"],
  [" ", "}"],
];
const color = s => esc(s).replace(/(&quot;.*?&quot;)|\b(export|async|function|const|return|await|import|from|if)\b|\b(\d+)\b/g, (m, str, kw) => `<span class="${str ? "str" : kw ? "kw" : "num"}">${m}</span>`);
const kind = s => s === "+" ? " add" : s === "-" ? " del" : "";
function drawStage() {
  const w = repo.s.wip;
  const pick = i => `<button type="button" class="line${kind(work[i][0])}" data-do="line" data-v="${i}" data-k="w${i}" data-f="w${i}"><b>${work[i][0]}</b><code>${color(work[i][1])}</code></button>`;
  const left = work.map(([s, text], i) => s === " " ? `<div class="line"><b></b><code>${color(text)}</code></div>` : w?.unstaged.includes(i) ? pick(i) : "").join("");
  $("#stage").innerHTML = `<div class="slab sheet"><h3>Unstaged <code>nearby.ts</code></h3>${left}</div>
<div class="slab sheet"><h3>Staged</h3>${w?.staged.length ? w.staged.map(pick).join("") : `<p class="hint">${w ? t("Clicked lines land here.", "Tıkladığın satırlar buraya iner.") : repo.s.stash.length ? t("Your changes are in the stash.", "Değişikliklerin stash’te.") : t("Everything is committed.", "Her şey commit’lendi.")}</p>`}
${w ? `<button type="button" class="solid" data-do="commit" data-k="commit"${w.staged.length ? "" : " disabled"}>${t(`Commit to ${esc(repo.s.head)}`, `${esc(repo.s.head)} branch’ine commit’le`)}</button>` : `<button type="button" class="solid" data-do="${repo.s.stash.length ? "pop" : "undo"}" data-k="commit">${repo.s.stash.length ? "Pop" : t("Undo", "Geri al")}</button>`}</div>`;
}

/* One file, four readings. [sign, text, commit] */
const file = [
  [" ", "const DEFAULT_LIMIT = 20;", 0], ["-", "const CACHE_TTL = 60;", 0], ["+", "const MAX_LIMIT = 50;", 2], ["+", "const CACHE_TTL = 300;", 2], [" ", "", 0],
  [" ", "async function search(query) {", 0], ["-", "  const term = query.text.trim();", 0], ["+", "  const term = normalize(query.text);", 2],
  ["+", "  const country = query.country;", 2], [" ", "  const hit = await cache.get(term);", 1], [" ", "  if (hit) return hit;", 1], [" ", "  return find({ term, country });", 0], [" ", "}", 0],
];
const past = [["Add place lookup", "Maya Chen"], ["Cache lookup results", "Deniz Kaya"], ["Scope search results by country", "Owen Reed"]];
let view = "split", leaf = 0;
function drawRead() {
  $("#views").innerHTML = ["Split", "Inline", "Blame", "History"].map(n => `<button type="button" data-do="view" data-v="${n.toLowerCase()}" data-k="v-${n}" aria-pressed="${view === n.toLowerCase()}">${n}</button>`).join("");
  let a = 0, b = 0;
  const all = file.map(([s, text, by], i) => ({ s, text, by, i, a: s === "+" ? 0 : ++a, n: s === "-" ? a : ++b }));
  const cell = (l, extra = "", em = "") => `<div class="line${extra || kind(l.s)}" data-f="${view === "history" ? "" : "f"}${l.i}">${em}<i>${l.n}</i><b>${extra ? "" : l.s}</b><code>${color(l.text)}</code></div>`;
  const el = $("#read");
  el.className = "world " + view;
  if (view === "split") {
    const left = [], right = [], gap = '<div class="line gap"></div>';
    const even = () => { while (left.length < right.length) left.push(gap); while (right.length < left.length) right.push(gap); };
    for (const l of all) {
      if (l.s === " ") even();
      if (l.s !== "+") left.push(l.s === " " ? cell({ ...l, n: l.a }).replace(/data-f="\w+"/, "") : cell(l));
      if (l.s !== "-") right.push(cell(l));
    }
    el.innerHTML = `<div class="book"><div class="slab sheet left"><h3>${t("Before", "Önce")}</h3>${left.join("")}</div><div class="slab sheet"><h3>${t("After", "Sonra")}</h3>${right.join("")}</div></div>`;
  } else if (view === "inline") el.innerHTML = `<div class="slab sheet left rise">${all.map(l => cell(l)).join("")}</div>`;
  else if (view === "blame") el.innerHTML = `<div class="slab sheet left rise">${all.filter(l => l.s !== "-").map(l => cell(l, " l" + l.by, `<em>${past[l.by][1]}</em>`)).join("")}</div>`;
  else {
    // The file as each commit left it, newest in front.
    el.innerHTML = [2, 1, 0].map((v, at) => `<button type="button" class="slab sheet leaf" data-do="leaf" data-v="${at}" data-k="leaf-${at}"><h3>${past[v][0]} <code>${past[v][1]}</code></h3>${all.filter(l => l.by <= v && (v === 2 ? l.s !== "-" : l.s !== "+")).map((l, i) => `<span class="line"><i>${i + 1}</i><b></b><code>${color(l.text)}</code></span>`).join("")}</button>`).join("");
    turnLeaf();
  }
}
const turnLeaf = () => $$(".leaf").forEach((l, i) => { l.dataset.i = i < leaf ? -1 : i - leaf; });

/* Commit rain. */
const excuses = [["wip", "wip"], ["fix", "fix"], ["fix fix", "fix fix"], ["final", "son"], ["final final", "son son"], ["please work", "lütfen çalış"], ["asdf", "asdf"], ["it works now", "bu sefer oldu"], ["it does not", "olmamış"], ["why", "neden"], ["oops", "tüh"], ["typo", "typo"], ["typo in the typo fix", "typo düzeltmesinde typo"], ["revert the revert", "revert’i revert et"], ["temp, do not merge", "geçici, merge etme"], ["who wrote this", "bunu kim yazdı"], ["it was me", "ben yazmışım"], ["friday deploy", "cuma deploy’u"], ["wip 2", "wip 2"], ["coffee", "kahve"], ["test", "deneme"], ["last one", "bu son"], ["last one, really", "bu gerçekten son"], ["done?", "bitti mi?"]];
// Stable made-up hashes, the same way repo.js makes its own.
const sha = i => (Math.imul(i + 101, 2654435761) >>> 0).toString(16).padStart(8, "0").slice(0, 7);
let wet = true, fallen = new Set();
function drawRain() {
  const n = excuses.length - fallen.size;
  $("#squash").textContent = wet ? t(`Squash ${n} commits`, `${n} commit’i squash et`) : t("Let it rain again", "Yine yağsın");
  if (!wet) {
    $("#sky").innerHTML = `<div class="trunk"></div><div class="slab lump l0"><i></i><div><strong>${t("Add country search", "Ülkeye göre aramayı ekle")}</strong>${YOU}, ${t(`${n} commits in one`, `${n} commit bir arada`)}</div><code>${sha(99)}</code></div>`;
    return;
  }
  $("#sky").innerHTML = excuses.map((e, i) => fallen.has(i) ? "" : `<button type="button" tabindex="-1" class="drop l${i % 10}" data-do="dry" data-v="${i}">${e[english ? 0 : 1]} <code>${sha(i)}</code></button>`).join("");
  // Fixed spread, so a language change does not reshuffle the sky.
  for (const d of $$(".drop")) {
    const i = +d.dataset.v, r = k => ((i + 1) * k) % 1, sets = { x: `${r(.618) * 98 - 6}%`, z: `${Math.round(r(.377) * 620 - 480)}px`, a: `${Math.round(r(.713) * 10 - 5)}deg`, t: `${7 + r(.291) * 7}s`, w: `${-r(.853) * 14}s`, rest: `${Math.round(r(.853) * 480)}px` };
    for (const k in sets) d.style.setProperty("--" + k, sets[k]);
  }
}
function squash() {
  const n = excuses.length - fallen.size;
  if (!wet) { wet = true; fallen.clear(); delete said.rain; drawRain(); drawSaid(); return; }
  const drops = $$(".drop").map(d => [d.offsetLeft, d.offsetTop, getComputedStyle(d).transform, d]);
  wet = false;
  drawRain();
  say("rain", `${n} commits became one. Nobody saw anything.`, `${n} commit tek commit oldu. Kimse bir şey görmedi.`);
  drawSaid();
  if (still.matches) return;
  const lump = $(".lump"), tilt = "rotateX(38deg)", tx = lump.offsetLeft + lump.offsetWidth / 2, ty = lump.offsetTop + 40;
  drops.forEach(([l, top, tf, d], i) => {
    lump.before(d);
    const go = d.animate([{ transform: tf, opacity: 1 }, { transform: `translate3d(${tx - l - d.offsetWidth / 2}px,${ty - top}px,30px) rotateX(38deg) scale(.7)`, opacity: 1 }], { duration: 480, delay: i * 26, easing: "cubic-bezier(.6,0,.9,.4)", fill: "both" });
    go.onfinish = () => { d.remove(); lump.animate([{ transform: "scale(1.05)" }, { transform: "scale(1)" }], { duration: 160, composite: "add" }); };
  });
  // The stack takes every hit in 3D, is pressed, then lies flat as an ordinary commit and main runs through it.
  const landed = 480 + drops.length * 26, all = landed + 900, at = ms => ms / all;
  // No opacity in here: it would flatten the stack and hide its layers.
  lump.animate([
    { transform: tilt + " scale(0)", easing: EASE },
    { transform: tilt, offset: at(500) },
    { transform: tilt, offset: at(landed + 100), easing: "ease-in" },
    { transform: tilt + " scale(1.06, .6)", offset: at(landed + 280), easing: EASE },
    { transform: "rotateX(0deg)" },
  ], { duration: all });
  $(".trunk").animate([{ transform: "translateZ(1px) scaleY(0)" }, { transform: "translateZ(1px)" }], { duration: 500, delay: all - 350, easing: EASE, fill: "backwards" });
}

/* Rebase tower. */
let plan = [], planned = "";
const BRANCH = "feature/search";
function drawPlan() {
  const key = repo.s.local[BRANCH] + repo.s.local.main;
  if (key !== planned) { planned = key; plan = repo.only(repo.s.local[BRANCH], repo.s.local.main).map(c => ({ id: c.id, action: "pick", msg: c.msg })); }
  const el = $("#plan"), ok = valid(plan), joins = a => a === "squash" || a === "fixup";
  $("#start").disabled = !ok || !plan.length;
  if (!plan.length) { el.innerHTML = `<p class="hint">${t("This branch is already part of main.", "Bu branch zaten main’in içinde.")}</p>`; return; }
  el.innerHTML = plan.map((p, i) => `<div class="brick slab l${1 + i % 4} ${p.action === "drop" ? "drop-it" : p.action}" data-f="p-${p.id}"><select data-act="${i}" data-k="act-${p.id}" aria-label="${t("Action for", "İşlem:")} ${esc(p.msg)}">${["pick", "squash", "drop"].map(a => `<option${a === p.action ? " selected" : ""}>${a}</option>`).join("")}</select><span>${esc(p.msg)}</span><button type="button" class="icon" data-do="shift" data-v="${i},-1" data-k="up-${p.id}" aria-label="${t("Move up", "Yukarı taşı")}: ${esc(p.msg)}"${i ? "" : " disabled"}>${icon("up")}</button><button type="button" class="icon" data-do="shift" data-v="${i},1" data-k="down-${p.id}" aria-label="${t("Move down", "Aşağı taşı")}: ${esc(p.msg)}"${i < plan.length - 1 ? "" : " disabled"}>${icon("lower")}</button></div>`).join("");
  let y = 0;
  [...el.children].forEach((b, i) => {
    const a = plan[i].action, stuck = joins(a) && i && ok;
    if (stuck) y -= 14; // squashed bricks touch the one above
    b.style.setProperty("--y", y + "px");
    b.className = `brick slab ${stuck ? b.previousElementSibling.className.match(/\bl\d\b/)[0] : "l" + (1 + i % 4)} ${a === "drop" ? "drop-it" : stuck ? "squash" : ""}`;
    y += (stuck ? 44 : 72) + 14;
  });
  el.style.setProperty("--h", y + "px");
}

/* Conflict. */
const parts = [["export const config = {"], ["  timeoutMs: 3000,", "  timeoutMs: 5000,"], ["  cache: true,"], ["  retries: 0,", "  retries: 1,"], ["};"]];
let choice = [null, null];
const facing = () => {
  const b = repo.s.local["fix/timeouts"];
  return repo.s.pending ?? (repo.clash(repo.s.local.main, b) ? { op: "merge", from: "fix/timeouts", into: "main" } : null);
};
function drawClash() {
  const p = facing(), names = p ?? { from: "fix/timeouts", into: "main" };
  let n;
  const plain = text => `<div class="line"><code>${color(text)}</code></div>`;
  const side = s => { n = -1; return parts.map(l => { if (!l[1]) return plain(l[0]); const k = ++n; return `<button type="button" class="line" data-do="side" data-v="${k},${s}" data-k="s${k}-${s}" data-f="s${k}-${s}" aria-pressed="${choice[k] === s}"${p ? "" : " disabled"}><code>${color(l[s])}</code></button>`; }).join(""); };
  n = -1;
  const mid = parts.map(l => { if (!l[1]) return plain(l[0]); const k = ++n, c = choice[k]; return c === null ? `<div class="line slot"><code>  ?</code></div>` : `<div class="line add" data-f="r${k}-${c}" data-from="s${k}-${c}"><code>${color(l[c])}</code></div>`; }).join("");
  $("#clash").innerHTML = `<div class="slab sheet left"><h3>Ours <code>${esc(names.into)}</code></h3>${side(0)}</div>
<div class="slab sheet"><h3>${t("Result", "Sonuç")} <code>config.ts</code></h3>${mid}${p ? `<button type="button" class="solid" data-do="resolve" data-k="resolve"${choice.includes(null) ? " disabled" : ""}>${t("Mark resolved", "Çözüldü işaretle")}</button>` : `<button type="button" class="solid" data-do="undo" data-k="resolve"${repo.done.length ? "" : " disabled"}>${t("Undo", "Geri al")}</button>`}</div>
<div class="slab sheet"><h3>Theirs <code>${esc(names.from)}</code></h3>${side(1)}</div>`;
}

/* Profiles. */
let home = false;
const passes = [
  { name: ["Work", "İş"], who: "Ada Example", mail: "ada@work.example.com", key: "~/.ssh/id_work", host: "Bitbucket Cloud", lane: 0, seed: 7 },
  { name: ["Personal", "Kişisel"], who: "Ada", mail: "ada@home.example.com", key: "~/.ssh/id_home", host: "GitHub", lane: 3, seed: 20 },
];
// ssh-keygen's walk over a grid: each visit raises a cell.
function relief(seed) {
  const W = 9, H = 9, cells = Array(W * H).fill(0);
  let x = 4, y = 4, s = seed;
  for (let i = 0; i < 96; i++) {
    s = Math.imul(s, 1103515245) + 12345 >>> 0;
    x = clamp(x - 4 + (s >>> 16 & 1 ? 1 : -1), 4) + 4;
    y = clamp(y - 4 + (s >>> 17 & 1 ? 1 : -1), 4) + 4;
    cells[y * W + x]++;
  }
  return cells.map(n => `<i data-n="${Math.min(n, 3)}"></i>`).join("");
}
function drawPeople() {
  $("#people").innerHTML = passes.map((p, i) => `<div class="slab pass l${p.lane}" data-pass="${i}"><div class="who"><span class="ava" aria-hidden="true">${p.who[0]}</span><strong>${p.name[english ? 0 : 1]}</strong><span>${p.who}</span><span>${p.mail}</span><em>${p.host}</em></div><div class="relief"><span aria-hidden="true">${relief(p.seed)}</span><code>${p.key}</code></div></div>`).join("");
  turnCard();
}
function turnCard() {
  $$(".pass").forEach((p, i) => { const back = i !== +home; p.classList.toggle("behind", back); p.ariaHidden = String(back); });
  $("#flip").textContent = home ? t("Switch to Work", "İş profiline geç") : t("Switch to Personal", "Kişisel profile geç");
}
function swapCards() {
  const from = $$(".pass").map(p => getComputedStyle(p).transform);
  home = !home;
  turnCard();
  if (still.matches) return;
  // One goes over and one under, so neither cuts through the other or covers the text.
  $$(".pass").forEach((p, i) => p.animate([{ transform: from[i] }, { transform: i === +home ? "translate3d(12%,-66%,-20px) rotateX(-24deg)" : "translate3d(0,40%,-40px) rotateX(24deg)", offset: .45 }, { transform: getComputedStyle(p).transform }], { duration: 900, easing: "ease-in-out" }));
}

/* Themes, in the order they sit around the block. */
const themes = [["sea-dark", "Night Sea", "Gece Denizi"], ["studio-light", "Studio Light", "Stüdyo Açık"], ["studio-dark", "Studio Dark", "Stüdyo Koyu"], ["light", "Light", "Açık"], ["dark", "Dark", "Koyu"]];
let turn = 0, spinning = null;
const dark = () => root.dataset.theme.endsWith("dark");
function drawCube() {
  const msgs = ["Keep cache for 300 s", "Document the API", "Find nearby places", "Set request limits", "Load map tiles", "Start Atlas API"];
  $("#cube").innerHTML = `<div class="turn">${themes.map(([id, en, tr]) => `<div class="wall" data-theme="${id}"><b>${t(en, tr)}</b><svg viewBox="0 0 80 270" aria-hidden="true"><path class="s0" d="M14 0V270"/><path class="s1" d="M14 200Q38 200 38 176V60Q38 22 14 22"/><path class="s2" d="M14 156Q62 156 62 130V110"/><circle class="l0" cx="14" cy="22" r="6"/><circle class="l0" cx="14" cy="66" r="6"/><circle class="l2" cx="62" cy="110" r="6"/><circle class="l0" cx="14" cy="154" r="6"/><circle class="l1" cx="38" cy="198" r="6"/><circle class="l0" cx="14" cy="242" r="6"/></svg>${msgs.map(m => `<span>${m}</span>`).join("")}</div>`).join("")}</div>`;
  $("#swatches").innerHTML = themes.map(([id, en, tr], i) => `<button type="button" data-do="theme" data-v="${i}" data-k="t-${id}">${t(en, tr)}</button>`).join("");
  paint();
}
function paint() {
  const at = ((turn % 5) + 5) % 5;
  root.dataset.theme = themes[at][0];
  $("#cube .turn").style.setProperty("--at", turn);
  $$(".wall").forEach((w, i) => w.classList.toggle("now", i === at));
  $$("#swatches button").forEach((b, i) => b.setAttribute("aria-pressed", String(i === at)));
  $("#theme use").setAttribute("href", dark() ? "#sun" : "#moon");
  $("#theme").ariaLabel = dark() ? t("Light theme", "Açık tema") : t("Dark theme", "Koyu tema");
  drawShot();
}

/* The real app. */
const alts = {
  graph: ["Commit graph with feature branches merging into main, release tags and the files changed in the selected commit", "Feature branch’lerin main’e merge edildiği commit grafiği, sürüm etiketleri ve seçili commit’te değişen dosyalar"],
  diff: ["Split diff of query.ts with the old and new versions side by side and the commit details", "query.ts dosyasının eski ve yeni sürümünü yan yana gösteren diff ve commit ayrıntıları"],
  classic: ["Classic commit graph with author initials on each branch and merge line", "Branch ve merge çizgilerinde yazar baş harflerini gösteren klasik commit grafiği"],
};
let shot = "graph";
function drawShot() {
  const names = Object.keys(alts), at = names.indexOf(shot);
  $$(".opts [data-shot]").forEach(b => b.setAttribute("aria-pressed", String(b.dataset.shot === shot)));
  $$("#shots button").forEach((b, i) => {
    const img = b.firstElementChild, name = b.dataset.shot;
    b.dataset.i = [0, 1, -1][(i - at + 3) % 3];
    const src = new URL((name === "classic" ? "graph-classic" : name + (themes[0][0] === root.dataset.theme ? "-sea" : dark() ? "-dark" : "-light")) + ".png", img.src).href;
    if (img.src !== src) img.src = src;
    img.alt = alts[name][english ? 0 : 1];
  });
}

function drawSaid() {
  for (const p of $$("[data-said]")) {
    const s = said[p.dataset.said], text = s ? t(s.en, s.tr) : "";
    if (p.textContent !== text) p.textContent = text;
    p.classList.toggle("bad", !!s?.bad);
  }
}
function render() {
  const focus = document.activeElement?.dataset?.k;
  travel($("#log"), drawLog);
  travel($("#stage"), drawStage, 170);
  travel($("#plan"), drawPlan);
  travel($("#clash"), drawClash, 150);
  drawSaid();
  refocus(focus);
}
const refocus = k => { if (k && document.activeElement?.dataset?.k !== k) $(`[data-k="${CSS.escape(k)}"]`)?.focus({ preventScroll: true }); };

/* Actions. */
const merge = (a, b) => report("features", repo.merge(a, b, YOU), `Merged ${a} into ${b}`, `${a}, ${b} branch’ine merge edildi`);
const rebase = (a, b) => report("features", repo.rebase(a, b), `Rebased ${a} onto ${b}`, `${a}, ${b} üzerine rebase edildi`);
const does = {
  undo(v, b) { repo.undo(); choice = [null, null]; report(b.closest("section").id, null, "Undone", "Geri alındı"); },
  redo() { repo.redo(); report("features", null, "Redone", "Yinelendi"); },
  pull() { report("features", repo.pull(), `Pulled ${repo.s.head}`, `${repo.s.head} pull edildi`); },
  push() { report("features", repo.push(), `Pushed ${repo.s.head}`, `${repo.s.head} push edildi`); },
  stash() { report("features", repo.stash(), "Changes stashed", "Değişiklikler stash’lendi"); },
  pop(v, b) { report(b.closest("section").id, repo.pop(), "Stash popped", "Stash geri getirildi"); },
  line(v) {
    const i = +v, out = repo.s.wip.staged.includes(i);
    repo.move([i], out ? "staged" : "unstaged", out ? "unstaged" : "staged");
    delete said.lines;
    render();
  },
  commit() {
    const left = repo.s.wip.unstaged.length;
    report("lines", repo.commit("Widen the nearby search", YOU),
      left ? `Committed. ${left} ${left === 1 ? "line stays" : "lines stay"} behind.` : "Committed, console.log and all.",
      left ? `Commit’lendi. ${left} satır geride kaldı.` : "Commit’lendi, console.log dahil.");
  },
  view(v) { view = v; leaf = 0; const k = document.activeElement?.dataset?.k; travel($("#read"), drawRead); refocus(k); },
  leaf(v) { leaf = +v === leaf ? (leaf + 1) % 3 : +v; turnLeaf(); },
  dry(v) { const d = $(`.drop[data-v="${v}"]`); fallen.add(+v); d.disabled = true; const tf = getComputedStyle(d).transform; const end = () => { d.remove(); if (wet && fallen.size === excuses.length) fallen.clear(), drawRain(); else $("#squash").textContent = wet ? t(`Squash ${excuses.length - fallen.size} commits`, `${excuses.length - fallen.size} commit’i squash et`) : $("#squash").textContent; }; still.matches ? end() : d.animate([{ transform: tf, opacity: 1 }, { transform: `${tf} translateZ(260px) rotateX(200deg)`, opacity: 0 }], { duration: 450, easing: "ease-in" }).onfinish = end; },
  shift(v) { const [i, d] = v.split(",").map(Number); plan.splice(i + d, 0, plan.splice(i, 1)[0]); render(); },
  rebase() { const r = repo.rebase(BRANCH, "main", plan.map(p => ({ ...p }))); report("rebase", r, `${r.from} commits became ${r.to}`, `${r.from} commit, ${r.to} oldu`); },
  side(v) { const [k, s] = v.split(",").map(Number); choice[k] = s; delete said.conflicts; render(); },
  resolve() { const p = facing(), r = repo.resolve(YOU, p); choice = [null, null]; report("conflicts", r, `${p.from} is merged. It is in the graph above.`, `${p.from} merge edildi. Yukarıdaki grafikte görebilirsin.`); },
  flip() { swapCards(); },
  // Shortest way round the block. It steps back to turn, then is a flat screen again.
  theme(v) {
    if ((turn - v) % 5 === 0) return;
    const cube = $("#cube"), flat = getComputedStyle(cube).transform;
    if (!still.matches) {
      cube.classList.add("spin");
      const spin = cube.animate([{ transform: flat }, { transform: "translateZ(calc(var(--w)*-1.7)) rotateX(-14deg)", offset: .45 }, { transform: flat }], { duration: 1100, easing: "ease-in-out" });
      // Only the last of several quick turns may hide the sides again.
      spinning = spin;
      spin.onfinish = () => { if (spinning === spin) cube.classList.remove("spin"); };
    }
    turn += ((+v - turn) % 5 + 7) % 5 - 2; paint(); },
};
$("#theme").onclick = () => does.theme(dark() ? 1 : 0);
$("#squash").onclick = squash;

let menuActs = [];
function menu(at, items) {
  const m = $("#menu"), box = at.getBoundingClientRect();
  menuActs = items.map(i => i[1]);
  m.innerHTML = items.map(([label], i) => `<button type="button" data-item="${i}">${esc(label)}</button>`).join("");
  m.showPopover();
  m.style.setProperty("left", Math.max(8, Math.min(box.left, innerWidth - m.offsetWidth - 8)) + "px");
  m.style.setProperty("top", (box.bottom + m.offsetHeight + 8 > innerHeight ? Math.max(8, box.top - m.offsetHeight - 4) : box.bottom + 4) + "px");
  m.firstElementChild.focus();
}
const joinItems = (a, b) => [[t(`Merge ${a} into ${b}`, `${a} branch’ini ${b} branch’ine merge et`), () => merge(a, b)], [t(`Rebase ${a} onto ${b}`, `${a} branch’ini ${b} üzerine rebase et`), () => rebase(a, b)]];
// Without dragging: a click offers the same two moves against the current branch.
const branchMenu = (at, b) => menu(at, b === repo.s.head ? Object.keys(repo.s.local).filter(o => o !== b).map(o => joinItems(o, b)[0]) : joinItems(b, repo.s.head));
$("#menu").addEventListener("keydown", e => {
  const d = { ArrowDown: 1, ArrowUp: -1 }[e.key], all = [...$("#menu").children];
  if (d) { e.preventDefault(); all[(all.indexOf(document.activeElement) + d + all.length) % all.length].focus(); }
});

document.addEventListener("click", e => {
  if (e.target.closest(".behind")) return swapCards();
  const b = e.target.closest("button");
  if (!b) return;
  if (b.dataset.item) { $("#menu").hidePopover(); menuActs[b.dataset.item](); }
  else if (b.dataset.branch) branchMenu(b, b.dataset.branch);
  else if (b.dataset.shot) {
    if (b.closest("#shots") && b.dataset.shot === shot) { const img = b.firstElementChild; $("#big img").src = img.src; $("#big img").alt = img.alt; $("#big").showModal(); }
    else { shot = b.dataset.shot; drawShot(); }
  } else if (b.dataset.do) does[b.dataset.do](b.dataset.v, b);
});
document.addEventListener("change", e => {
  if (!e.target.dataset.act) return;
  plan[e.target.dataset.act].action = e.target.value;
  if (valid(plan)) delete said.rebase; else say("rebase", ...errors.plan, true);
  render();
});
$("#close").onclick = () => $("#big").close();
$("#big").addEventListener("click", e => { if (e.target === e.currentTarget) e.currentTarget.close(); });

/* Pointer: dragging a branch, turning a scene, leaning toward the pointer.
   Touch has no branch drag because it would block scrolling; a tap opens the same menu. */
let held = null, turned = null, dropped = false;
const over = e => { const b = document.elementFromPoint(e.clientX, e.clientY)?.closest("[data-branch]"); return b && b.dataset.branch !== held.name ? b : null; };
const drop = () => { held?.ghost?.remove(); held = null; turned = null; root.classList.remove("dragging", "turning"); $(".over")?.classList.remove("over"); };
document.addEventListener("pointerdown", e => {
  if (e.button) return;
  const b = e.target.closest("[data-branch]");
  if (b && e.pointerType !== "touch") { held = { name: b.dataset.branch, el: b, x: e.clientX, y: e.clientY }; return; }
  const world = !e.target.closest("select") && e.target.closest(".scene")?.firstElementChild;
  if (world && !["app", "cube"].includes(world.id)) turned = { world, x: e.clientX, y: e.clientY, ox: world.ox ?? 0, oy: world.oy ?? 0 };
});
const seen = new Set();
const eye = new IntersectionObserver(list => {
  for (const { isIntersecting, target: s } of list) {
    seen[isIntersecting ? "add" : "delete"](s);
    // The one entrance: a scene swings in from the back the first time it is seen.
    if (isIntersecting && s.classList.contains("far")) { s.classList.replace("far", "near"); setTimeout(() => s.classList.remove("near"), 1300); }
  }
}, { rootMargin: "0px 0px -18%" });
$$(".scene").forEach(s => { if (!still.matches && !["app", "sky"].includes(s.firstElementChild.id)) s.classList.add("far"); eye.observe(s); });
let leanAt = 0;
document.addEventListener("pointermove", e => {
  if (held) {
    if (!held.ghost) {
      if (Math.hypot(e.clientX - held.x, e.clientY - held.y) < 6) return;
      held.ghost = held.el.cloneNode(true);
      held.ghost.classList.add("ghost");
      for (const k of ["branch", "k"]) delete held.ghost.dataset[k];
      document.body.append(held.ghost);
      root.classList.add("dragging");
    }
    held.ghost.style.setProperty("transform", `translate(${e.clientX + 12}px,${e.clientY + 8}px) rotate(-4deg)`);
    $(".over")?.classList.remove("over");
    over(e)?.classList.add("over");
    return;
  }
  if (turned) {
    const { world } = turned, dx = e.clientX - turned.x, dy = e.clientY - turned.y;
    if (!turned.on && Math.hypot(dx, dy) < 6) return;
    turned.on = true;
    root.classList.add("turning");
    world.ox = clamp(turned.ox + dx * .25, 42);
    world.oy = clamp(turned.oy - dy * .2, 24);
    world.style.setProperty("--ox", world.ox);
    world.style.setProperty("--oy", world.oy);
    return;
  }
  if (e.pointerType === "touch" || still.matches || leanAt) return;
  leanAt = requestAnimationFrame(() => {
    leanAt = 0;
    for (const s of seen) {
      s.firstElementChild.style.setProperty("--mx", (e.clientX / innerWidth * 2 - 1).toFixed(3));
      s.firstElementChild.style.setProperty("--my", (e.clientY / innerHeight * 2 - 1).toFixed(3));
    }
  });
});
document.addEventListener("pointerup", e => {
  const { ghost, name } = held ?? {}, b = ghost && over(e), moved = ghost || turned?.on;
  drop();
  if (!moved) return;
  dropped = true;
  // The click that ends a drag comes next. Open the menu after it, so it is neither a click nor a dismissal.
  setTimeout(() => { dropped = false; if (b?.isConnected) menu(b, joinItems(name, b.dataset.branch)); });
});
document.addEventListener("pointercancel", drop);
document.addEventListener("dragstart", e => e.preventDefault());
document.addEventListener("click", e => { if (dropped) { e.preventDefault(); e.stopPropagation(); } }, true);
document.addEventListener("keydown", e => { if (e.key === "Escape") drop(); });

/* Scrolling puts the hero's window together. Small screens and reduced motion keep it apart. */
const hero = $(".hero"), app = $("#app");
function assemble() {
  const room = hero.offsetHeight - innerHeight;
  const p = room > innerHeight / 2 ? clamp(scrollY / (room * .8), 1) : 0;
  hero.style.setProperty("--p", (p * p * (3 - 2 * p)).toFixed(4));
}
addEventListener("scroll", assemble, { passive: true });
addEventListener("resize", assemble);

const agent = navigator.userAgent;
const os = /Windows/.test(agent) ? "win" : /Android|iPhone|iPad/.test(agent) ? "" : /Mac/.test(agent) ? "mac" : /Ubuntu|Debian/.test(agent) ? "deb" : /Linux/.test(agent) ? "linux" : "";
if (os) $(`[data-os="${os}"]`).classList.add("yours");

function language() {
  const lang = english ? "en" : "tr";
  root.lang = lang;
  labels.forEach(el => { el.textContent = el.dataset[lang]; });
  description.content = description.dataset[lang];
  document.title = t("GitCachalot: the free, open-source GitKraken alternative", "GitCachalot: ücretsiz, açık kaynak GitKraken alternatifi");
  $("#language").textContent = english ? "TR" : "EN";
  $("#language").ariaLabel = english ? "Türkçeye geç" : "Switch to English";
  $(".brand").href = english ? "./" : "./?lang=tr";
  $("#nav").ariaLabel = t("Main", "Ana menü");
  app.ariaLabel = t("The GitCachalot window: toolbar, branch list, commit graph and commit details", "GitCachalot penceresi: araç çubuğu, branch listesi, commit grafiği ve commit ayrıntıları");
  $("#close").ariaLabel = t("Close", "Kapat");
  drawRead(); drawRain(); drawPeople(); drawCube(); render();
}
$("#language").onclick = () => {
  english = !english;
  const url = new URL(location.href);
  if (english) url.searchParams.delete("lang");
  else url.searchParams.set("lang", "tr");
  history.replaceState(null, "", url);
  language();
};
language();
assemble();
// The scenes above a linked section have only now got their height, so go to it again, without the ride.
if (location.hash) document.getElementById(location.hash.slice(1))?.scrollIntoView({ behavior: "instant" });
