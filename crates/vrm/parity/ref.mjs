// Reference run with the real @pixiv/three-vrm + three-vrm-animation in Node.
// Usage: node ref.mjs model.vrm out.json clip.vrma...
import fs from 'node:fs';
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { VRMLoaderPlugin, VRMUtils } from '@pixiv/three-vrm';
import { VRMAnimationLoaderPlugin, createVRMAnimationClip, VRMLookAtQuaternionProxy } from '@pixiv/three-vrm-animation';

// No DOM: fake image decoding (pixels don't affect the pose).
globalThis.self = globalThis;
globalThis.createImageBitmap = () => {};
THREE.ImageBitmapLoader.prototype.load = function (url, onLoad) {
  setTimeout(() => onLoad({ width: 1, height: 1, close() {} }));
};
console.warn = () => {};

const parse = (path, plugin) =>
  new Promise((res, rej) => {
    const loader = new GLTFLoader();
    loader.register(plugin);
    const b = fs.readFileSync(path);
    loader.parse(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength), '', res, rej);
  });

const [modelPath, outPath, ...clips] = process.argv.slice(2);
const FRAMES = (process.env.FRAMES || '1,30,60,120,240').split(',').map(Number);
const out = { nodes: null, clips: {} };
for (const clipPath of clips) {
  // Fresh model per clip, like the Rust side.
  const gltf = await parse(modelPath, (p) => new VRMLoaderPlugin(p));
  const vrm = gltf.userData.vrm;
  VRMUtils.rotateVRM0(vrm);
  const nodes = await gltf.parser.getDependencies('node');
  const watch = new Set();
  for (const b of Object.values(vrm.humanoid.humanBones)) watch.add(nodes.indexOf(b.node));
  for (const j of vrm.springBoneManager?.joints ?? []) watch.add(nodes.indexOf(j.bone));
  const ids = [...watch].filter((i) => i >= 0).sort((a, b) => a - b);
  out.nodes = ids;
  const proxy = new VRMLookAtQuaternionProxy(vrm.lookAt);
  proxy.name = 'VRMLookAtQuaternionProxy';
  vrm.scene.add(proxy);
  const anim = (await parse(clipPath, (p) => new VRMAnimationLoaderPlugin(p))).userData.vrmAnimations[0];
  const mixer = new THREE.AnimationMixer(vrm.scene);
  mixer.clipAction(createVRMAnimationClip(anim, vrm)).play();
  const rec = {};
  const v = new THREE.Vector3();
  for (let f = 1; f <= FRAMES[FRAMES.length - 1]; f++) {
    mixer.update(1 / 60);
    vrm.update(1 / 60);
    vrm.scene.updateMatrixWorld(true);
    if (FRAMES.includes(f)) rec[f] = ids.map((i) => nodes[i].getWorldPosition(v).toArray());
  }
  out.clips[clipPath.split('/').pop()] = rec;
}
fs.writeFileSync(outPath, JSON.stringify(out));
console.log('ok', Object.keys(out.clips).length, 'clips', out.nodes.length, 'nodes');
