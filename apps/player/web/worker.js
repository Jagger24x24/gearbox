// A worker: the first one runs the player, one reads files, the others do the jobs they are given.

import start, { Player, bring_back, piece_arrived, reading_ended, work } from "./gearbox-player.js";

const PROGRAM = "gearbox-player_bg.wasm";
/** For each thread. Maps nest deeply. */
const STACK = 4 << 20;

let player = null;

const actions = {
  resize: ({ width, height }) => player.resize(width, height),
  key: ({ name, pressed, repeats, text }) => player.key(name, pressed, repeats, text),
  point: ({ right, down }) => player.point(right, down),
  leave: () => player.leave(),
  press: ({ button, isDown }) => player.press(button, isDown),
  scroll: ({ down }) => player.scroll(down ? -1 : 1),
  focus: ({ focused }) => player.focus(focused),
  rest: () => postMessage({ kind: "cursor", isHidden: player.hides_cursor() }),
  isFullScreen: ({ isFull }) => player.set_full_screen(isFull),
  drop: ({ name, content }) => player.drop_map(name, content),
  pad: ({ number, isSony, buttons, right, down }) => player.pad(number, isSony, buttons, right, down),
  unplug: ({ number }) => player.unplug_pad(number),
};

/** Read a file in pieces, straight into the memory that the workers share. */
async function read({ number, address }) {
  let status = 0;
  try {
    const answer = await fetch(address);
    // A refusal has a reason too, which only the ones from other sites need.
    if (answer.ok || address.startsWith("/web/")) {
      const pieces = answer.body.getReader();
      for (let piece = await pieces.read(); !piece.done; piece = await pieces.read()) {
        piece_arrived(number, piece.value);
      }
    }
    status = answer.status;
  } catch (error) {
    console.warn(address, error);
  }
  reading_ended(number, status);
}

/** Done once this worker can read files. */
let readerStarted = null;

async function open({ canvas, width, height, kept, map }) {
  const [module, files] = await Promise.all([
    WebAssembly.compileStreaming(fetch(PROGRAM)),
    fetch("/files.json").then((answer) => answer.text()),
  ]);
  const { memory } = await start({ module_or_path: module, thread_stack_size: STACK });
  postMessage({ kind: "memory", module, memory });
  for (const [path, content] of kept) bring_back(path, content);
  player = await Player.open(canvas, width, height, files);
  if (map) player.load_map(map);
  postMessage({ kind: "ready" });
  const draw = () => {
    player.draw();
    requestAnimationFrame(draw);
  };
  draw();
}

onmessage = async ({ data }) => {
  if (data.kind === "work") {
    await start({ module_or_path: data.module, memory: data.memory, thread_stack_size: STACK });
    const jobs = new MessageChannel();
    jobs.port1.onmessage = () => {
      work();
      jobs.port2.postMessage(null);
    };
    jobs.port2.postMessage(null);
  } else if (data.kind === "reader") {
    readerStarted = start({ module_or_path: data.module, memory: data.memory, thread_stack_size: STACK });
  } else if (data.kind === "read") {
    await readerStarted;
    await read(data);
  } else if (data.kind === "start") {
    await open(data);
  } else if (player) {
    actions[data.kind](data);
  }
};

// The page hears of other errors by itself, but not of those in promises.
onunhandledrejection = ({ reason }) => postMessage({ kind: "failed", text: String(reason?.message ?? reason) });
