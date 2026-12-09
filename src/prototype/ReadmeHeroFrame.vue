<script setup lang="ts">
// The README hero: the product's unified window (the Sidebar with requests from different Agents and the open request
// beside it, see readmeHeroMock.ts) in a fake macOS window on a soft backdrop. The window's content is a page of its own
// (readme-hero-inbox.html) so that it gets the window's viewport. The query is passed on to it: `lang=zh`, `theme=dark`,
// `scene=idle`; `w=` and `h=` set the window's size (1000 x 640 by default).
import { readParams } from "./readmeHeroMock";
import "./annotations.css";
import "./readme-hero.css";

const params = readParams();
const src = `/prototype/readme-hero-inbox.html${location.search}`;
const windowStyle = {
  "--rp-win-w": `${params.width}px`,
  "--rp-win-h": `${params.height}px`,
};
</script>

<template>
  <div class="an-stage rh-stage">
    <div class="an-window" data-platform="mac" :style="windowStyle">
      <iframe class="rh-content" :src="src" title="AskHuman"></iframe>
      <div class="an-lights" aria-hidden="true"><i></i><i></i><i></i></div>
    </div>
  </div>
</template>
