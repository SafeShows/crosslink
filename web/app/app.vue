<script setup lang="ts">
import { useFeed } from '~/composables/useFeed'

const { info, status, transport, note, clock, craft } = useFeed()

// Re-render ages once a second.
const now = ref(Date.now())
onMounted(() => setInterval(() => (now.value = Date.now()), 1000))

const rows = computed(() => Object.values(craft.value).sort((a, b) => a.id.localeCompare(b.id)))
const km = (m: number) => (m / 1000).toLocaleString(undefined, { maximumFractionDigits: 1 })
const age = (t: number) => (t ? `${Math.max(0, (now.value - t) / 1000).toFixed(0)} s` : '–')
const mode = (r: { landed: boolean, onRails: boolean, receivedAt: number }) =>
  !r.receivedAt ? 'no state yet' : r.landed ? 'landed' : r.onRails ? 'coasting' : 'thrusting'
</script>

<template>
  <main>
    <header>
      <h1>{{ info?.name ?? 'Crosslink' }} <small>mission control</small></h1>
      <p class="status">
        {{ status }}<span v-if="transport"> · via {{ transport }}</span>
      </p>
      <p v-if="note" class="note">
        {{ note }}
      </p>
    </header>

    <section v-if="clock" class="clock">
      Server time <strong>{{ clock.ut.toFixed(1) }} s</strong>
      <span v-if="clock.paused"> (paused: no pilot online)</span>
      <span v-else> at {{ clock.rate }}×</span>
    </section>

    <table v-if="rows.length">
      <thead>
        <tr>
          <th>Craft</th><th>Owner</th><th>Body</th><th>From centre</th><th>Speed</th><th>Mode</th><th>Updated</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="r in rows" :key="r.id">
          <td><code>{{ r.id }}</code></td>
          <td>{{ r.owner || '–' }}</td>
          <td>{{ r.receivedAt ? r.body : '–' }}</td>
          <td>{{ r.receivedAt ? `${km(r.radius)} km` : '–' }}</td>
          <td>{{ r.receivedAt ? `${r.speed.toFixed(0)} m/s` : '–' }}</td>
          <td>{{ mode(r) }}</td>
          <td>{{ age(r.receivedAt) }}</td>
        </tr>
      </tbody>
    </table>
    <p v-else-if="transport" class="empty">
      No craft in flight.
    </p>
  </main>
</template>

<style>
:root { color-scheme: dark; font-family: system-ui, sans-serif; background: #0d1117; color: #e6edf3; }
main { max-width: 64rem; margin: 2rem auto; padding: 0 1rem; }
h1 { margin: 0 0 .25rem; font-size: 1.5rem; }
h1 small { font-weight: 400; color: #8b949e; }
.status { margin: 0; color: #8b949e; }
.note { color: #d29922; }
.clock { margin: 1rem 0; }
table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
th, td { text-align: left; padding: .4rem .6rem; border-bottom: 1px solid #30363d; }
th { color: #8b949e; font-weight: 500; }
.empty { color: #8b949e; }
</style>
