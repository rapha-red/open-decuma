<script lang="ts" module>
  const P = {
    start: 'M3 11l9-7 9 7v9a1 1 0 0 1-1 1h-5v-6h-6v6H4a1 1 0 0 1-1-1z',
    chat: 'M4 5h16v11H9l-5 4z',
    konto: 'M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM4 21a8 8 0 0 1 16 0',
    mehr: 'M4 6h16M4 12h16M4 18h16',
    sidebar: 'M4 4h16v16H4zM9 4v16',
    back: 'M19 12H5M11 6l-6 6 6 6',
    right: 'M9 6l6 6-6 6',
    down: 'M6 9l6 6 6-6',
    up: 'M6 15l6-6 6 6',
    close: 'M6 6l12 12M18 6L6 18',
    eye: 'M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z',
    eyeoff: 'M3 3l18 18M10.6 5.1A10 10 0 0 1 12 5c6 0 10 7 10 7a17 17 0 0 1-3 3.6M6.6 6.6A17 17 0 0 0 2 12s4 7 10 7a10 10 0 0 0 4.4-1M9.9 9.9a3 3 0 0 0 4.2 4.2',
    check: 'M5 12l5 5 9-10',
    ring: 'M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z',
    plus: 'M12 5v14M5 12h14',
    eingang: 'M3 13l3-8h12l3 8v6H3zM3 13h5l1 3h6l1-3h5',
    belege: 'M7 3h7l5 5v13H7zM14 3v5h5M10 13h6M10 17h6',
    auswertungen: 'M4 20h16M7 16v-5M12 16V6M17 16v-8',
    kamera: 'M4 8h3l2-3h6l2 3h3v11H4zM12 17a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z',
    hochladen: 'M12 16V4M7 9l5-5 5 5M4 20h16',
    erledigen: 'M4 7l2 2 3-3M12 8h8M4 15l2 2 3-3M12 16h8',
    links: 'M15 6l-6 6 6 6',
    suche: 'M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM15.5 15.5L20 20',
    kopieren: 'M8 8h12v12H8zM16 8V4H4v12h4',
    einnahmen: 'M3 12h12M11 7l5 5-5 5M20 4v16',
    ausgaben: 'M21 12H9M13 7l-5 5 5 5M4 4v16',
    runterladen: 'M12 4v12M7 11l5 5 5-5M4 20h16',
    glocke: 'M6 16V11a6 6 0 0 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0',
    lohn: 'M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM3 20a6 6 0 0 1 12 0M16 4.5a3 3 0 0 1 0 6M18 14a5 5 0 0 1 3 6',
    steuern: 'M3 16h14M5 16V8M10 16V8M15 16V8M3 8l7-4 7 4z',
    mandanten: 'M4 21V6l8-3v18M12 9h8v12M3 21h18M8 9v.01M8 13v.01M8 17v.01M16 13v.01M16 17v.01',
    punkte: 'M5 12h.01M12 12h.01M19 12h.01',
  }
  export type IconName = keyof typeof P
  export const isIconName = (x: string): x is IconName => x in P
</script>

<script lang="ts">
  // `d`: the path data of an icon from elsewhere (an extension's entry), in place of `name`.
  let { name, d, size = 20 }: { name?: IconName; d?: string; size?: number } = $props()
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d={d ?? (name ? P[name] : '')} /></svg>
