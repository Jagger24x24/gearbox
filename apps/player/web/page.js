// The page: it passes on what the user does, plays the sound, keeps files and starts workers.
// The player itself runs in a worker, because only workers may wait.

const canvas = document.querySelector("canvas");
const notice = document.querySelector("p");
const CURSOR_SHOWN = 3000;
/** The player's numbers for the left, middle and right button, in the order that browsers have. */
const BUTTONS = [0, 2, 1];

function say(text) {
  notice.textContent = text;
}

/** The files to keep for the next visit. */
class Drawer {
  static async open() {
    const drawer = new Drawer();
    drawer.database = await new Promise((resolve, reject) => {
      const request = indexedDB.open("gearbox", 1);
      request.onupgradeneeded = () => request.result.createObjectStore("files");
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    return drawer;
  }

  keep(path, content) {
    const files = this.database.transaction("files", "readwrite").objectStore("files");
    content ? files.put(content, path) : files.delete(path);
  }

  async everything() {
    const files = this.database.transaction("files").objectStore("files");
    const result = (request) => new Promise((resolve, reject) => {
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    const [paths, contents] = await Promise.all([result(files.getAllKeys()), result(files.getAll())]);
    return paths.map((path, number) => [path, contents[number]]);
  }
}

let sound = null;

async function openSpeakers({ place, length, rate }, memory) {
  sound = new AudioContext({ sampleRate: rate, latencyHint: "interactive" });
  await sound.audioWorklet.addModule("speakers.js");
  const options = { numberOfInputs: 0, outputChannelCount: [2], processorOptions: { place, length, memory } };
  new AudioWorkletNode(sound, "ring", options).connect(sound.destination);
}

/** Browsers stay silent until the user does something. */
function wakeSound() {
  if (sound?.state === "suspended") sound.resume();
}

function toggleFullScreen() {
  const change = document.fullscreenElement ? document.exitFullscreen() : canvas.requestFullscreen();
  change.catch((error) => console.warn("full screen:", error.message));
}

function listen(player) {
  const tell = (kind, values = {}) => player.postMessage({ kind, ...values });
  const pixels = () => ({
    width: Math.round(canvas.clientWidth * devicePixelRatio),
    height: Math.round(canvas.clientHeight * devicePixelRatio),
  });
  new ResizeObserver(() => tell("resize", pixels())).observe(canvas);

  const key = (event, pressed) => {
    wakeSound();
    // Leave the browser its own shortcuts.
    // A release always counts, or the key would stay down.
    if (pressed && (event.ctrlKey || event.metaKey || event.altKey || event.code === "F12")) return;
    event.preventDefault();
    tell("key", { name: event.code, pressed, repeats: event.repeat, text: event.key });
  };
  addEventListener("keydown", (event) => key(event, true));
  addEventListener("keyup", (event) => key(event, false));

  const press = (event, isDown) => {
    const button = BUTTONS[event.button];
    if (button !== undefined) tell("press", { button, isDown });
  };

  let hiding = 0;
  canvas.addEventListener("pointermove", (event) => {
    tell("point", { right: event.offsetX * devicePixelRatio, down: event.offsetY * devicePixelRatio });
    canvas.style.cursor = "";
    clearTimeout(hiding);
    hiding = setTimeout(() => tell("rest"), CURSOR_SHOWN);
  });
  canvas.addEventListener("pointerleave", () => tell("leave"));
  canvas.addEventListener("pointerdown", (event) => {
    wakeSound();
    canvas.setPointerCapture(event.pointerId);
    press(event, true);
  });
  canvas.addEventListener("pointerup", (event) => press(event, false));
  canvas.addEventListener("contextmenu", (event) => event.preventDefault());
  canvas.addEventListener("wheel", (event) => {
    event.preventDefault();
    tell("scroll", { down: event.deltaY > 0 });
  }, { passive: false });
  addEventListener("blur", () => tell("focus", { focused: false }));
  addEventListener("focus", () => tell("focus", { focused: true }));
  document.addEventListener("fullscreenchange", () => {
    tell("isFullScreen", { isFull: Boolean(document.fullscreenElement) });
    // Otherwise Esc leaves full screen instead of pausing.
    if (document.fullscreenElement) navigator.keyboard?.lock?.(["Escape"]);
  });

  addEventListener("dragover", (event) => event.preventDefault());
  addEventListener("drop", async (event) => {
    event.preventDefault();
    const [file] = event.dataTransfer.files;
    if (file) tell("drop", { name: file.name, content: new Uint8Array(await file.arrayBuffer()) });
  });

  addEventListener("gamepaddisconnected", (event) => tell("unplug", { number: event.gamepad.index }));
  const readPads = () => {
    const pads = navigator.getGamepads().filter((pad) => pad?.connected);
    // Steam adds a copy of each controller, which would double every press.
    const real = pads.filter((pad) => !/28de.*11ff/i.test(pad.id));
    for (const pad of real.length ? real : pads) {
      // Other layouts would mix up the buttons.
      if (pad.mapping === "standard") {
        wakeSound();
        tell("pad", {
          number: pad.index,
          isSony: /054c|playstation|dualsense|dualshock/i.test(pad.id),
          buttons: Float32Array.from(pad.buttons, (button) => button.value),
          right: pad.axes[0],
          down: pad.axes[1],
        });
      }
    }
  };
  // More often than the screen is drawn, for presses to count at once.
  setInterval(() => document.hasFocus() && readPads(), 4);
}

async function start() {
  if (!crossOriginIsolated) throw new Error("Open this page as http://localhost, from `gearbox web serve`.");
  if (!navigator.gpu) throw new Error("This browser has no WebGPU. Chrome and Edge have it.");
  const drawer = await Drawer.open();
  let shared = null;
  let reader = null;
  const startWorker = (kind) => {
    const worker = new Worker("worker.js", { type: "module" });
    worker.onmessage = answer;
    worker.onerror = fail;
    worker.postMessage({ kind, module: shared.module, memory: shared.memory });
    return worker;
  };
  const player = new Worker("worker.js", { type: "module" });
  const answer = ({ data }) => {
    switch (data.kind) {
      case "memory":
        shared = data;
        reader = startWorker("reader");
        break;
      case "worker":
        startWorker("work");
        break;
      case "read":
        reader.postMessage(data);
        break;
      case "keep":
        drawer.keep(data.path, data.content);
        break;
      case "speakers":
        openSpeakers(data, shared.memory).catch((error) => console.warn("sound:", error));
        break;
      case "ready":
        say("");
        canvas.focus();
        listen(player);
        break;
      case "cursor":
        canvas.style.cursor = data.isHidden ? "none" : "";
        break;
      case "copy":
        navigator.clipboard.writeText(data.text).catch((error) => console.warn("copy:", error.message));
        break;
      case "browse":
        open(data.address, "_blank", "noopener");
        break;
      case "fullscreen":
        toggleFullScreen();
        break;
      case "quit":
        say("You can close this page.");
        break;
      case "failed":
        fail({ message: data.text });
        break;
    }
  };
  let failed = false;
  const fail = ({ message }) => {
    // Only the first error tells what went wrong.
    if (failed) return;
    failed = true;
    player.terminate();
    say(`The player stopped: ${message}\nReload the page to go on.`);
  };
  player.onmessage = answer;
  player.onerror = fail;
  const target = canvas.transferControlToOffscreen();
  player.postMessage({
    kind: "start",
    canvas: target,
    width: Math.round(canvas.clientWidth * devicePixelRatio),
    height: Math.round(canvas.clientHeight * devicePixelRatio),
    kept: await drawer.everything(),
    map: new URLSearchParams(location.search).get("map"),
  }, [target]);
}

start().catch((error) => say(error.message));
