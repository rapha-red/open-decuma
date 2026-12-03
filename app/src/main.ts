import { mount } from 'svelte'
import './fonts/fonts.css'
import './tokens.css'
import './app.css'
import './einnahmen.css'
import App from './App.svelte'
import { rueckkehrLesen } from './lib/bankzugang'

// Before anything reads the address: the bank's answer leaves it (ADR 0058).
rueckkehrLesen()
mount(App, { target: document.getElementById('app')! })
