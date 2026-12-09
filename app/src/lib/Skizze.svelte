<script lang="ts" module>
  export type Art = 'bank' | 'firma' | 'rechnung' | 'meldung' | 'belege' | 'umsaetze'
</script>

<script lang="ts">
  // A small line drawing for a task card of the Startseite: ink strokes, one accent stroke.
  let { art }: { art: Art } = $props()
</script>

<svg viewBox="0 0 160 96" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  {#if art === 'bank'}
    <path d="M52 34l28-14 28 14M54 34h52M58 40v28M72 40v28M88 40v28M102 40v28M50 72h60" />
    <path class="akzent" d="M116 56h20m-6-6l6 6-6 6" />
  {:else if art === 'firma'}
    <rect x="56" y="14" width="48" height="66" rx="2" />
    <path d="M64 28l3 3 6-6M78 28h18M64 44l3 3 6-6M78 44h18M64 60h8v8h-8zM78 64h18" />
    <path class="akzent" d="M114 42v12m-6-6h12" />
  {:else if art === 'rechnung'}
    <rect x="56" y="12" width="48" height="70" rx="2" />
    <path d="M64 22h16M64 36h32M64 44h24M64 52h28M64 64h32M64 68h32" />
    <path class="akzent" d="M80 74h16" />
  {:else if art === 'meldung'}
    <rect x="44" y="14" width="64" height="68" rx="2" />
    <path d="M52 24h8v6h-8zM52 36h8v6h-8zM66 27h30M66 39h30M52 54h48M52 58h48M70 70h30" />
    <path class="akzent" d="M116 24h6v48h-6M122 48h10" />
  {:else if art === 'belege'}
    <path d="M44 16h28l8 8v54H44zM72 16v8h8M52 34h20M52 42h20M52 50h14" />
    <path d="M104 52h22v22h-22zM104 58h8l3 5h4l3-5h4" />
    <path class="akzent" d="M84 48h16m-5-5l5 5-5 5" />
  {:else}
    <path d="M38 14h44v68H38zM46 26h28M46 34h28M46 42h28M46 58h28M46 66h28" />
    <path d="M100 36h24l8 8v38h-32z" />
    <path class="akzent" d="M78 50c10 0 10 16 22 16M110 62l4 4 8-8" />
  {/if}
</svg>

<style>
  svg {
    width: 100%;
    height: 100%;
    color: var(--ink);
  }
  .akzent {
    stroke: var(--accent);
  }
</style>
