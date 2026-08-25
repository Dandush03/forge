/**
 * The gallery's entry point.
 *
 * Both stylesheets are imported here, once, exactly as a consuming app would — so
 * if an export path breaks, the gallery is the first thing to notice.
 */
import '@dandush03/charts-vue/charts.css'
import '@dandush03/jobs-vue/panel.css'
import { provideQueuePanel } from '@dandush03/jobs-vue'
import { createApp } from 'vue'

import App from './App.vue'
import { galleryQueue } from './live'

const { client, live, base } = galleryQueue(import.meta.env, window.location.search)

const app = createApp(App)
// Whether the panel is driving a real server is the single most important thing a
// reader of this gallery needs to know, so the App is told and says so.
app.provide('gallery-live', live)
app.provide('gallery-api', base)
provideQueuePanel(app, client)
app.mount('#app')
