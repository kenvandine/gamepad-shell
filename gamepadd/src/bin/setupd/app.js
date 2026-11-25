// gamepad-setupd's phone page. See gamepad-setupd.rs.
"use strict";

const COLOURS = { blue: "#3A7BD5", green: "#3E9B5F", orange: "#E95420", purple: "#8A4FBF", red: "#C7323B", teal: "#1F8C8C", pink: "#D2558F", yellow: "#C99A00" };
const $ = (id) => document.getElementById(id);
let profile = null;
let chosenColour = null;
let polling = null;

function show(section) {
  for (const id of ["pair", "wait", "profile", "ended"]) $(id).hidden = id !== section;
}

function status(text, error) {
  $("status").textContent = text || "";
  $("status").classList.toggle("error", !!error);
}

async function api(method, path, body, type) {
  const options = { method, credentials: "same-origin", headers: {} };
  if (body !== undefined) {
    options.body = type ? body : JSON.stringify(body);
    options.headers["Content-Type"] = type || "application/json";
  }
  const response = await fetch(path, options);
  let json = {};
  try { json = await response.json(); } catch (e) { /* empty */ }
  if (!response.ok) throw new Error(json.error || ("HTTP " + response.status));
  return json;
}

function finish(text) {
  clearInterval(polling);
  $("ended-text").textContent = text;
  show("ended");
  status("");
}

async function pair(secret) {
  status("Connecting…");
  try {
    const reply = await api("POST", "/api/pair", { secret });
    if (reply.result === "paired") {
      status("");
      waitForAllow();
    } else if (reply.result === "wrong") {
      show("pair");
      status("That code isn't right. " + reply.left + (reply.left === 1 ? " try left." : " tries left."), true);
    } else {
      finish("This setup has ended. Start it again from the device.");
    }
  } catch (e) {
    show("pair");
    status("Couldn't connect: " + e.message, true);
  }
}

function waitForAllow() {
  show("wait");
  clearInterval(polling);
  polling = setInterval(async () => {
    try {
      const { stage } = await api("GET", "/api/state");
      if (stage === "approved") {
        clearInterval(polling);
        loadProfile();
        watchEnd();
      } else if (stage === "ended" || stage === "unpaired") {
        finish("The device didn't allow this phone, or the setup ended.");
      }
    } catch (e) {
      finish("The device stopped the setup.");
    }
  }, 1000);
}

function watchEnd() {
  polling = setInterval(async () => {
    try {
      const { stage } = await api("GET", "/api/state");
      if (stage !== "approved") finish("The device stopped the setup.");
    } catch (e) {
      finish("The device stopped the setup.");
    }
  }, 3000);
}

function drawAvatar() {
  const avatar = $("avatar");
  avatar.style.background = COLOURS[chosenColour] || COLOURS.blue;
  if (profile.photoUrl) {
    avatar.innerHTML = "";
    const img = document.createElement("img");
    img.src = profile.photoUrl;
    img.width = 160; img.height = 160;
    avatar.appendChild(img);
  } else {
    const initial = ($("name").value.trim().match(/[\p{L}\p{N}]/u) || ["?"])[0].toUpperCase();
    avatar.textContent = initial;
  }
}

async function loadProfile() {
  try {
    profile = await api("GET", "/api/profile");
  } catch (e) {
    status("Couldn't load the player: " + e.message, true);
    return;
  }
  $("name").value = profile.name || "";
  chosenColour = profile.colour;
  const swatches = $("swatches");
  swatches.innerHTML = "";
  for (const colour of profile.colours) {
    const b = document.createElement("button");
    b.className = "swatch";
    b.style.background = COLOURS[colour] || "#888";
    b.setAttribute("aria-label", colour);
    b.setAttribute("aria-pressed", String(colour === chosenColour));
    b.addEventListener("click", () => {
      chosenColour = colour;
      for (const other of swatches.children) other.setAttribute("aria-pressed", String(other === b));
      drawAvatar();
    });
    swatches.appendChild(b);
  }
  drawAvatar();
  show("profile");
}

// ------------------------------------------------------------ photo crop

const crop = { image: null, zoom: 1, x: 0, y: 0 };

function drawCrop() {
  const canvas = $("canvas");
  const ctx = canvas.getContext("2d");
  const img = crop.image;
  const base = Math.max(512 / img.naturalWidth, 512 / img.naturalHeight);
  const scale = base * crop.zoom;
  const w = img.naturalWidth * scale, h = img.naturalHeight * scale;
  crop.x = Math.min(0, Math.max(512 - w, crop.x));
  crop.y = Math.min(0, Math.max(512 - h, crop.y));
  ctx.fillStyle = "#000";
  ctx.fillRect(0, 0, 512, 512);
  ctx.drawImage(img, crop.x, crop.y, w, h);
}

function openCrop(file) {
  if (!file) return;
  const url = URL.createObjectURL(file);
  const img = new Image();
  img.onload = () => {
    crop.image = img;
    crop.zoom = 1;
    $("zoom").value = "1";
    const base = Math.max(512 / img.naturalWidth, 512 / img.naturalHeight);
    crop.x = (512 - img.naturalWidth * base) / 2;
    crop.y = (512 - img.naturalHeight * base) / 2;
    $("crop").hidden = false;
    drawCrop();
    $("crop").scrollIntoView({ behavior: "smooth" });
  };
  img.onerror = () => status("That photo couldn't be opened.", true);
  img.src = url;
}

function setZoom(zoom) {
  const old = crop.zoom;
  crop.zoom = zoom;
  // Zoom around the centre.
  crop.x = 256 - (256 - crop.x) * (zoom / old);
  crop.y = 256 - (256 - crop.y) * (zoom / old);
  drawCrop();
}

(function dragging() {
  const canvas = $("canvas");
  let last = null;
  canvas.addEventListener("pointerdown", (e) => { last = [e.clientX, e.clientY]; canvas.setPointerCapture(e.pointerId); });
  canvas.addEventListener("pointermove", (e) => {
    if (!last || !crop.image) return;
    const k = 512 / canvas.getBoundingClientRect().width;
    crop.x += (e.clientX - last[0]) * k;
    crop.y += (e.clientY - last[1]) * k;
    last = [e.clientX, e.clientY];
    drawCrop();
  });
  canvas.addEventListener("pointerup", () => { last = null; });
})();

async function savePhoto() {
  $("crop-save").disabled = true;
  status("Sending the photo…");
  const blob = await new Promise((resolve) => $("canvas").toBlob(resolve, "image/png"));
  try {
    await api("POST", "/api/photo", blob, "image/png");
    profile.photoUrl = URL.createObjectURL(blob);
    $("crop").hidden = true;
    drawAvatar();
    status("Photo saved.");
  } catch (e) {
    status("Couldn't save the photo: " + e.message, true);
  } finally {
    $("crop-save").disabled = false;
  }
}

async function saveProfile() {
  const name = $("name").value.trim();
  if (!name) { status("Type a name first.", true); return; }
  $("save").disabled = true;
  try {
    await api("POST", "/api/profile", { name, colour: chosenColour });
    status("Saved.");
  } catch (e) {
    status("Couldn't save: " + e.message, true);
  } finally {
    $("save").disabled = false;
  }
}

$("pair-button").addEventListener("click", () => pair($("code").value));
$("code").addEventListener("keydown", (e) => { if (e.key === "Enter") pair($("code").value); });
$("take").addEventListener("click", () => $("camera").click());
$("choose").addEventListener("click", () => $("library").click());
$("camera").addEventListener("change", (e) => openCrop(e.target.files[0]));
$("library").addEventListener("change", (e) => openCrop(e.target.files[0]));
$("zoom").addEventListener("input", (e) => setZoom(parseFloat(e.target.value)));
$("crop-cancel").addEventListener("click", () => { $("crop").hidden = true; });
$("crop-save").addEventListener("click", savePhoto);
$("name").addEventListener("input", drawAvatar);
$("save").addEventListener("click", saveProfile);
$("done").addEventListener("click", async () => {
  try { await api("POST", "/api/done"); } catch (e) { /* ending anyway */ }
  finish("All set. You can close this page.");
});

// The QR code's token is in the URL fragment, which browsers never send
// to the server; take it and clear it so it isn't left in the history.
const token = new URLSearchParams(location.hash.slice(1)).get("t");
if (token) {
  history.replaceState(null, "", "/");
  pair(token);
} else {
  // A reload after pairing keeps the session cookie.
  api("GET", "/api/state").then(({ stage }) => {
    if (stage === "approved") { loadProfile(); watchEnd(); }
    else if (stage === "paired") waitForAllow();
    else show("pair");
  }, () => show("pair"));
}
