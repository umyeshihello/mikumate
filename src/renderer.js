import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { VRMLoaderPlugin, VRMUtils } from '@pixiv/three-vrm';
import { VRMAnimationLoaderPlugin, createVRMAnimationClip, VRMLookAtQuaternionProxy } from '@pixiv/three-vrm-animation';

const mate = window.mate;
const log = (...a) => { console.log(...a); mate.log(a.join(' ')); };

// ---------- scene: orthographic camera in screen pixels (y up from window bottom) ----------
let W = innerWidth, H = innerHeight, GROUND = 0;
const renderer = new THREE.WebGLRenderer({ alpha: true, antialias: true, premultipliedAlpha: false });
renderer.setPixelRatio(devicePixelRatio);
renderer.setSize(W, H);
renderer.setClearColor(0x000000, 0);
renderer.outputColorSpace = THREE.SRGBColorSpace;
document.body.appendChild(renderer.domElement);

const scene = new THREE.Scene();
const camera = new THREE.OrthographicCamera(0, W / 200, H / 200, 0, -50, 50);
camera.position.set(0, 0, 10);
scene.add(new THREE.AmbientLight(0xffffff, 0.6));
const sun = new THREE.DirectionalLight(0xffffff, 2.2);
sun.position.set(0.4, 1.0, 1.2);
scene.add(sun);

// World units are METRES (spring-bone hair physics breaks if the VRM is scaled up to pixels).
// Behaviour logic works in screen pixels via P; the camera frustum maps metres -> pixels.
const root = new THREE.Group();          // character anchor: feet centre, in metres
const P = new THREE.Vector3();           // character anchor in screen pixels (y up from window bottom)
scene.add(root);
const lookTarget = new THREE.Object3D(); // where the eyes look
scene.add(lookTarget);

// ---------- state ----------
let cfg = { size: 380, muted: false, bubbles: true, walk: true };
let vrm = null, mixer = null, ppm = 200, modelHeight = 1.5;
let hipsRest = 0.9, hipsSit = 0.5;
const clips = {};
let current = null, currentName = '';
let cursor = { x: -9999, y: -9999 };    // window CSS px, y down
let state = 'idle', stateTime = 0, nextThink = 3;
let walkTarget = 0, facing = 0, facingGoal = 0;
let vel = new THREE.Vector2(), grab = new THREE.Vector2(), pressAt = null, pressPos = null;
let expr = {}, blinkT = 2.5, talkLevel = 0, headLook = new THREE.Vector2(), lookWeight = 1;
let voices = [], audioCtx = null, analyser = null, audioBuf = null;
let testMode = false;

const ANIMS = {
  idle: 'Male_Idle', idle2: 'Male_HappyIdle', catwalk: 'Catwalk_Idle', walk: 'Standard_Walk',
  happy: 'Happy', wave: 'Wave', bow: 'Bow', sit: 'Sit_Down', bashful: 'Bashful',
  samba: 'samba_dancing', wavedance: 'Male_WaveDance', uprock: 'Bboy_Uprock', breakdance: 'Male_Breakdance',
  flip: 'Backflip', runflip: 'Male_Run2Flip',
};
const DANCES = ['samba', 'wavedance', 'uprock'];

const LINES = {
  greet: ['Hi there! ♪', 'Miku, ready to go~!', 'Let\'s work hard today!'],
  click: ['Hehe, that tickles!', 'Yes? ♪', 'Need something?', 'Leek break, maybe?', 'Mi~ku mi~ku!'],
  drag: ['W-whoa!', 'Put me down~!', 'So high!'],
  drop: ['Safe landing!', 'Ta-da!', 'Phew~'],
  idle: ['♪ ~ ♪', 'Don\'t forget to drink water!', 'Take a little stretch break?', 'La la la~'],
  dance: ['Let\'s dance! ♪', 'Music time!'],
  sit: ['I\'ll sit here for a bit~'],
};
const pick = (a) => a[Math.floor(Math.random() * a.length)];

// ---------- loading ----------
const loader = new GLTFLoader();
loader.register((p) => new VRMLoaderPlugin(p));
loader.register((p) => new VRMAnimationLoaderPlugin(p));
const parse = (buf) => new Promise((res, rej) => loader.parse(buf, '', res, rej));

async function loadModel() {
  let buf;
  try { buf = await mate.readFile('model'); } catch (e) { showHint(true); return; }
  const gltf = await parse(buf);
  const v = gltf.userData.vrm;
  if (!v) throw new Error('Not a VRM file');
  if (vrm) { root.remove(vrm.scene); VRMUtils.deepDispose(vrm.scene); }
  VRMUtils.removeUnnecessaryVertices(gltf.scene);
  VRMUtils.combineSkeletons?.(gltf.scene);
  VRMUtils.rotateVRM0(v);
  v.scene.traverse((o) => { o.frustumCulled = false; });
  if (v.lookAt) {
    const proxy = new VRMLookAtQuaternionProxy(v.lookAt);
    proxy.name = 'VRMLookAtQuaternionProxy';
    v.scene.add(proxy);
    v.lookAt.target = lookTarget;
  }
  vrm = v;
  root.add(vrm.scene);
  vrm.update(0);
  vrm.scene.updateMatrixWorld(true);
  const box = new THREE.Box3().setFromObject(vrm.scene);
  modelHeight = Math.max(0.5, box.max.y - Math.min(0, box.min.y));
  const hips = vrm.humanoid.getNormalizedBoneNode('hips');
  hipsRest = hips.getWorldPosition(new THREE.Vector3()).y - root.position.y;
  mixer = new THREE.AnimationMixer(vrm.scene);
  mixer.addEventListener('finished', onFinished);
  for (const k in clips) delete clips[k];
  current = null;
  await Promise.all(Object.entries(ANIMS).map(async ([k, f]) => {
    try {
      const g = await parse(await mate.readFile('anim:' + f));
      const va = g.userData.vrmAnimations?.[0];
      if (va) clips[k] = createVRMAnimationClip(va, vrm);
    } catch (e) { log('anim failed', f, e.message); }
  }));
  measureSit();
  applySize();
  showHint(false);
  log('model loaded', vrm.meta?.name || vrm.meta?.title || '?', 'height', modelHeight.toFixed(2), 'clips', Object.keys(clips).length);
}

function measureSit() {
  if (!clips.sit) return;
  const a = mixer.clipAction(clips.sit);
  a.reset().play(); a.time = clips.sit.duration - 0.01; a.weight = 1;
  mixer.update(0); vrm.update(0); vrm.scene.updateMatrixWorld(true);
  const p = vrm.humanoid.getNormalizedBoneNode('hips').getWorldPosition(new THREE.Vector3());
  hipsSit = p.y - root.position.y;
  a.stop();
  mixer.update(0);
}

function applySize() {
  ppm = cfg.size / modelHeight;
  updateCamera();
  if (!root.userData.placed) {
    P.set(W * 0.78, GROUND, 0);
    root.userData.placed = true;
  }
  syncRoot();
  vrm.update(0);
  vrm.springBoneManager?.reset();
}

function updateCamera() {
  camera.left = 0; camera.right = W / ppm; camera.top = H / ppm; camera.bottom = 0;
  camera.near = -50; camera.far = 50;
  camera.position.set(0, 0, 10);
  camera.updateProjectionMatrix();
}
function syncRoot() {
  root.position.set(P.x / ppm, P.y / ppm, 0);
  root.updateMatrixWorld(true);
}

// ---------- animation helpers ----------
function play(name, { once = false, fade = 0.35, speed = 1 } = {}) {
  const clip = clips[name];
  if (!clip || !mixer) return false;
  const a = mixer.clipAction(clip);
  if (current === a && !once) return true;
  a.reset();
  a.setLoop(once ? THREE.LoopOnce : THREE.LoopRepeat, Infinity);
  a.clampWhenFinished = once;
  a.timeScale = speed;
  a.enabled = true;
  a.setEffectiveWeight(1);
  if (current && current !== a) a.crossFadeFrom(current, fade, false);
  a.play();
  current = a; currentName = name;
  return true;
}

function setState(s) { state = s; stateTime = 0; }

function onFinished(e) {
  if (e.action !== current) return;
  if (state === 'emote' || state === 'dance' || state === 'land') toIdle();
  else if (state === 'sitting-down') { setState('sitting'); nextThink = 8 + Math.random() * 12; }
  else if (state === 'standing-up') toIdle();
}

function toIdle() {
  setState('idle');
  facingGoal = 0;
  play(Math.random() < 0.8 ? 'idle' : 'idle2');
  nextThink = 4 + Math.random() * 7;
  setExpr({});
}

function emote(name, line, ex = { happy: 0.8 }) {
  if (!vrm) return;
  setState(DANCES.includes(name) ? 'dance' : 'emote');
  facingGoal = 0;
  play(name, { once: !DANCES.includes(name) });
  if (DANCES.includes(name)) setTimeout(() => { if (state === 'dance') toIdle(); }, 12000);
  setExpr(ex);
  if (line) say(line);
}

function sitDown() {
  if (!clips.sit) return;
  setState('sitting-down');
  facingGoal = 0;
  play('sit', { once: true, fade: 0.25 });
  setExpr({ relaxed: 0.6 });
  say('sit');
}

function standUp() {
  // play the sit clip backwards to stand up again
  const a = mixer.clipAction(clips.sit);
  a.paused = false; a.timeScale = -1.3; a.setLoop(THREE.LoopOnce, 1); a.clampWhenFinished = true;
  if (a.time <= 0) a.time = clips.sit.duration;
  a.play();
  setState('standing-up');
}

// ---------- expressions / blink / lipsync ----------
function setExpr(map) { expr = map; }
function updateExpressions(dt) {
  const em = vrm.expressionManager;
  if (!em) return;
  for (const n of ['happy', 'relaxed', 'surprised', 'sad', 'angry']) {
    const cur = em.getValue(n) ?? 0;
    em.setValue(n, cur + ((expr[n] || 0) - cur) * Math.min(1, dt * 8));
  }
  blinkT -= dt;
  let blink = 0;
  if (blinkT < 0.15) blink = Math.sin(Math.max(0, blinkT) / 0.15 * Math.PI);
  if (blinkT <= 0) blinkT = 2 + Math.random() * 4;
  if ((expr.happy || 0) > 0.5) blink *= 0.3; // happy eyes are already closed-ish on most VRoid models
  em.setValue('blink', blink);
  if (analyser) {
    analyser.getFloatTimeDomainData(audioBuf);
    let s = 0; for (const x of audioBuf) s += x * x;
    talkLevel += (Math.min(1, Math.sqrt(s / audioBuf.length) * 8) - talkLevel) * 0.5;
  } else talkLevel *= 0.8;
  em.setValue('aa', talkLevel);
}

// ---------- speech: bubble + optional user voice files ----------
const bubble = document.getElementById('bubble');
let bubbleT = 0;
function say(cat) {
  const text = LINES[cat] ? pick(LINES[cat]) : cat;
  if (cfg.bubbles && text) { bubble.textContent = text; bubble.style.display = 'block'; bubbleT = 3.2; }
  const vs = voices.filter((v) => v.cat === cat);
  if (!cfg.muted && vs.length) playVoice(pick(vs).path);
}
async function playVoice(p) {
  try {
    audioCtx ||= new AudioContext();
    const buf = await audioCtx.decodeAudioData(await mate.readFile('voice:' + p));
    const src = audioCtx.createBufferSource();
    src.buffer = buf;
    analyser = audioCtx.createAnalyser(); analyser.fftSize = 1024;
    audioBuf = new Float32Array(analyser.fftSize);
    src.connect(analyser); analyser.connect(audioCtx.destination);
    src.onended = () => { analyser = null; };
    src.start();
  } catch (e) { log('voice failed', e.message); }
}

// ---------- behaviour ----------
function think() {
  const r = Math.random();
  if (cfg.walk && r < 0.45) {
    const margin = cfg.size * 0.4;
    walkTarget = margin + Math.random() * (W - 2 * margin);
    if (Math.abs(walkTarget - P.x) < 60) return toIdle();
    setState('walk');
    play('walk', { fade: 0.25 });
    setExpr({});
  } else if (r < 0.6) emote(pick(['wave', 'happy', 'bashful', 'catwalk']), Math.random() < 0.5 ? 'idle' : null, { happy: 0.5 });
  else if (r < 0.72) sitDown();
  else if (r < 0.78) emote(pick(DANCES), 'dance');
  else { if (Math.random() < 0.4) say('idle'); toIdle(); }
}

function worldFromCursor(c) { return new THREE.Vector2(c.x, H - c.y); }

function update(dt) {
  stateTime += dt;
  const pos = P;
  const c = worldFromCursor(cursor);
  const walkSpeed = 0.85 * ppm;

  switch (state) {
    case 'idle':
      if (stateTime > nextThink) think();
      break;
    case 'walk': {
      const dir = Math.sign(walkTarget - pos.x);
      facingGoal = dir * 1.25;
      if (Math.abs(facing - facingGoal) < 0.35) pos.x += dir * walkSpeed * dt;
      if (Math.abs(walkTarget - pos.x) < 4) toIdle();
      break;
    }
    case 'sitting-down':
    case 'sitting':
    case 'standing-up':
      if (state === 'sitting' && stateTime > nextThink) standUp();
      break;
    case 'held': {
      const target = c.clone().sub(grab);
      vel.set((target.x - pos.x) / Math.max(dt, 1e-3), (target.y - pos.y) / Math.max(dt, 1e-3));
      pos.x += (target.x - pos.x) * Math.min(1, dt * 18);
      pos.y += (target.y - pos.y) * Math.min(1, dt * 18);
      root.rotation.z += (THREE.MathUtils.clamp(-vel.x * 0.0006, -0.5, 0.5) - root.rotation.z) * Math.min(1, dt * 6);
      break;
    }
    case 'fall':
      vel.y -= 9.8 * ppm * dt;
      vel.x *= Math.pow(0.4, dt);
      pos.x += vel.x * dt; pos.y += vel.y * dt;
      root.rotation.z *= Math.pow(0.05, dt);
      if (pos.y <= GROUND) {
        pos.y = GROUND; root.rotation.z = 0;
        setState('land');
        play(Math.random() < 0.5 ? 'happy' : 'bow', { once: true, fade: 0.15 });
        setExpr({ happy: 0.9 });
        say('drop');
      }
      break;
  }
  // keep inside the screen
  const m = cfg.size * 0.25;
  pos.x = THREE.MathUtils.clamp(pos.x, m, W - m);
  if (state !== 'held' && state !== 'fall') {
    // sitting: lower the body so she sits on the taskbar edge with legs dangling
    let sitDrop = 0;
    if (vrm && (state.startsWith('sitting') || state === 'standing-up')) {
      const hy = vrm.humanoid.getNormalizedBoneNode('hips').getWorldPosition(new THREE.Vector3()).y;
      const local = hy - root.position.y;
      const f = THREE.MathUtils.clamp((hipsRest - local) / Math.max(0.05, hipsRest - hipsSit), 0, 1);
      sitDrop = f * Math.max(0, hipsSit - 0.06) * ppm;
    }
    pos.y += (GROUND - sitDrop - pos.y) * Math.min(1, dt * 12);
  }
  facing += (facingGoal - facing) * Math.min(1, dt * 7);
  root.rotation.y = facing;
  syncRoot();

  // eyes follow the cursor; it sits "in front of the screen"
  lookTarget.position.set(c.x / ppm, c.y / ppm, 1.2);
}

// head turns toward the cursor on top of the animation
const _q = new THREE.Quaternion(), _pq = new THREE.Quaternion(), _e = new THREE.Euler(), _v = new THREE.Vector3();
function applyHeadLook(dt) {
  const head = vrm.humanoid.getNormalizedBoneNode('head');
  if (!head) return;
  const want = ['idle', 'sitting', 'land', 'emote'].includes(state) && cursor.x > -9000 ? 1 : 0;
  lookWeight += (want - lookWeight) * Math.min(1, dt * 4);
  head.getWorldPosition(_v).multiplyScalar(ppm);
  const dx = cursor.x - _v.x, dy = (H - cursor.y) - _v.y, dz = ppm * 1.2;
  const yaw = THREE.MathUtils.clamp(Math.atan2(dx, dz) - root.rotation.y, -0.7, 0.7);
  const pitch = THREE.MathUtils.clamp(Math.atan2(dy, Math.hypot(dx, dz)), -0.45, 0.45);
  headLook.x += (yaw - headLook.x) * Math.min(1, dt * 6);
  headLook.y += (pitch - headLook.y) * Math.min(1, dt * 6);
  _e.set(-headLook.y * 0.7 * lookWeight, headLook.x * 0.7 * lookWeight, 0, 'YXZ');
  _q.setFromEuler(_e);
  // express the world-space rotation in the head's parent space
  head.parent.updateWorldMatrix(true, false);
  head.parent.getWorldQuaternion(_pq);
  const rootQ = root.getWorldQuaternion(new THREE.Quaternion());
  _q.premultiply(rootQ).multiply(rootQ.clone().invert());
  const local = _pq.clone().invert().multiply(_q).multiply(_pq);
  head.quaternion.premultiply(local);
}

// ---------- hit testing & mouse ----------
const px = new Uint8Array(4);
let overChar = false;
function hitTest() {
  if (!vrm) {
    const r = hint.getBoundingClientRect();
    return hint.style.display !== 'none' && cursor.x >= r.left && cursor.x <= r.right && cursor.y >= r.top && cursor.y <= r.bottom;
  }
  if (cursor.x < 0 || cursor.y < 0 || cursor.x >= W || cursor.y >= H) return false;
  const gl = renderer.getContext();
  const dpr = renderer.getPixelRatio();
  const x = Math.floor(cursor.x * dpr), y = Math.floor((H - cursor.y) * dpr);
  // sample a small cross so thin hair strands are still grabbable
  for (const [ox, oy] of [[0, 0], [3, 0], [-3, 0], [0, 3], [0, -3]]) {
    gl.readPixels(x + ox, y + oy, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
    if (px[3] > 20) return true;
  }
  return false;
}

addEventListener('mousedown', (e) => {
  if (!vrm || e.button !== 0) return;
  pressAt = performance.now();
  pressPos = { x: e.clientX, y: e.clientY };
});
addEventListener('mousemove', (e) => {
  if (pressPos && state !== 'held' && Math.hypot(e.clientX - pressPos.x, e.clientY - pressPos.y) > 6) {
    const c = worldFromCursor({ x: e.clientX, y: e.clientY });
    grab.set(c.x - P.x, c.y - P.y);
    setState('held');
    play(clips.bashful ? 'bashful' : 'idle', { fade: 0.2 });
    setExpr({ surprised: 0.8 });
    say('drag');
  }
});
addEventListener('mouseup', (e) => {
  if (!pressPos) return;
  pressPos = null;
  if (state === 'held') {
    setState('fall');
    vel.multiplyScalar(0.35);
  } else if (performance.now() - pressAt < 400) onClick();
});
addEventListener('dblclick', () => vrm && emote(pick(DANCES), 'dance'));
addEventListener('contextmenu', (e) => { e.preventDefault(); mate.menu(); });

let clickCount = 0, clickReset = 0;
function onClick() {
  if (state === 'sitting') { standUp(); say('click'); return; }
  if (!['idle', 'walk', 'emote'].includes(state)) return;
  clickCount++; clickReset = 2;
  if (clickCount >= 5) { clickCount = 0; emote('flip', 'Watch this!', { happy: 1 }); return; }
  emote(pick(['wave', 'happy', 'bashful', 'bow']), 'click', { happy: 0.9 });
}

const hint = document.getElementById('hint');
hint.addEventListener('click', () => mate.chooseModel());
function showHint(v) { hint.style.display = v ? 'block' : 'none'; }

// ---------- main loop ----------
const clock = new THREE.Clock();
function frame() {
  requestAnimationFrame(frame);
  const dt = Math.min(clock.getDelta(), 0.05);
  if (vrm) {
    update(dt);
    mixer.update(dt);
    applyHeadLook(dt);
    updateExpressions(dt);
    vrm.update(dt);
    clickReset -= dt; if (clickReset < 0) clickCount = 0;
  }
  renderer.render(scene, camera);
  const over = state === 'held' || pressPos ? true : hitTest();
  if (over !== overChar) { overChar = over; mate.hit(over); }
  // bubble follows the head
  if (bubbleT > 0 && vrm) {
    bubbleT -= dt;
    const head = vrm.humanoid.getNormalizedBoneNode('head').getWorldPosition(_v).multiplyScalar(ppm);
    bubble.style.left = head.x + 'px';
    bubble.style.top = (H - head.y - cfg.size * 0.17) + 'px';
    bubble.style.opacity = Math.min(1, bubbleT * 3);
    if (bubbleT <= 0) bubble.style.display = 'none';
  }
}

// ---------- wiring ----------
mate.on('cursor', (c) => { if (!testMode) cursor = c; });
mate.on('cfg', (c) => { cfg = { ...cfg, ...c }; if (vrm) applySize(); });
mate.on('voices', (v) => { voices = v; });
mate.on('load-model', async () => { try { await loadModel(); toIdle(); say('greet'); } catch (e) { log('load failed', e.message); showHint(true); } });
mate.on('cmd', (c) => {
  if (!vrm) return;
  if (c === 'wave') emote('wave', 'greet');
  else if (c === 'dance') emote(pick(DANCES), 'dance');
  else if (c === 'sit') sitDown();
  else if (c === 'bow') emote('bow', null, { happy: 0.6 });
  else if (c === 'flip') emote('flip', 'Watch this!', { happy: 1 });
});
mate.on('init', async (d) => {
  cfg = { ...cfg, ...d.cfg };
  GROUND = d.ground; testMode = d.test;
  voices = await mate.voices();
  requestAnimationFrame(frame);
  try { await loadModel(); } catch (e) { log('load failed', e.message); showHint(true); }
  if (vrm) { toIdle(); play('wave', { once: true }); setState('emote'); setExpr({ happy: 0.8 }); say('greet'); }
  if (testMode) runTest();
});
addEventListener('resize', () => {
  W = innerWidth; H = innerHeight;
  renderer.setSize(W, H);
  updateCamera();
});

// ---------- scripted self-test (MIKU_TEST=dir) ----------
async function runTest() {
  const wait = (s) => new Promise((r) => setTimeout(r, s * 1000));
  const snap = (n) => mate.snap(n);
  if (!vrm) { await wait(1); await snap('00-nomodel'); return mate.testDone(); }
  cfg.walk = false;
  await wait(1.2); await snap('01-greet-wave');
  toIdle(); cursor = { x: P.x - 300, y: H - GROUND - cfg.size * 1.1 }; await wait(2); await snap('02-idle-look-left');
  cursor = { x: P.x, y: H - GROUND - cfg.size * 0.6 };
  await wait(0.3);
  renderer.render(scene, camera);
  const onBody = hitTest();
  const s0 = cursor; cursor = { x: 30, y: 30 }; renderer.render(scene, camera); const onEmpty = hitTest(); cursor = s0;
  log('hit over body:', onBody, ' hit empty space:', onEmpty);
  play('wave', { once: true }); setState('emote'); await wait(2.2); await snap('02b-wave');
  walkTarget = W * 0.35; setState('walk'); play('walk'); await wait(1.5); await snap('03-walk');
  toIdle(); await wait(0.5);
  sitDown(); await wait(6); await snap('04-sitting');
  setState('held'); grab.set(0, cfg.size * 0.8); play('bashful'); setExpr({ surprised: 0.8 }); say('drag');
  cursor = { x: W * 0.5, y: H * 0.3 }; await wait(1); await snap('05-held');
  setState('fall'); vel.set(0, 0); await wait(1.5); await snap('06-landed');
  emote('samba', 'dance'); await wait(3); await snap('07-dance');
  log('final state', state, 'pos', P.x.toFixed(0), P.y.toFixed(0));
  mate.testDone();
}
