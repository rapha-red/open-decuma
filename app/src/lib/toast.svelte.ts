// A short confirmation at the bottom. With an undo it stays 10 seconds, otherwise about 3.
export const toastState = $state({ text: '', undo: null as null | (() => void), id: 0 })
let timer: ReturnType<typeof setTimeout> | undefined

export function toast(text: string, undo?: () => void) {
  clearTimeout(timer)
  toastState.text = text
  toastState.undo = undo ?? null
  toastState.id++
  timer = setTimeout(() => (toastState.text = ''), undo ? 10_000 : 3_000)
}

export function dismiss() {
  clearTimeout(timer)
  toastState.text = ''
}
