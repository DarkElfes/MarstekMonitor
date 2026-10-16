'use strict';
(() => {
  const api = window.marstek;
  const $ = (id) => document.getElementById(id);
  const HISTORY_MIN = 10;

  let lang = 'uk';
  let settings = null;
  let state = null;
  let logLines = [];
  const history = []; // { t, bat, grid, pv }

  const t = (key, vars = {}) => {
    const s = (I18N[lang] && I18N[lang][key]) ?? I18N.en[key] ?? key;
    return s.replace(/\{(\w+)\}/g, (_, k) => (vars[k] ?? ''));
  };

  // ---------- formatting ----------
  const fmtW = (w) => {
    if (w == null) return '—';
    const a = Math.abs(w);
    return a >= 1000 ? `${(w / 1000).toFixed(2)}<small>kW</small>` : `${Math.round(w)}<small>W</small>`;
  };
  const fmtWplain = (w) => (w == null ? '—' : Math.abs(w) >= 1000 ? `${(w / 1000).toFixed(2)} kW` : `${Math.round(w)} W`);
  const fmtWh = (wh) => {
    if (wh == null) return '—';
    if (Math.abs(wh) >= 1e6) return `${(wh / 1e6).toFixed(2)} MWh`;
    if (Math.abs(wh) >= 1000) return `${(wh / 1000).toFixed(2)} kWh`;
    return `${Math.round(wh)} Wh`;
  };
  const ago = (ts) => {
    const s = Math.max(0, Math.round((Date.now() - ts) / 1000));
    if (s < 60) return t('ago_s', { n: s });
    if (s < 3600) return t('ago_m', { n: Math.floor(s / 60) });
    return t('ago_h', { n: Math.floor(s / 3600) });
  };
  const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  // ---------- i18n ----------
  function applyLang() {
    document.documentElement.lang = lang === 'uk' ? 'uk' : 'en';
    document.querySelectorAll('[data-i18n]').forEach((el) => (el.textContent = t(el.dataset.i18n)));
    document.querySelectorAll('[data-i18n-title]').forEach((el) => (el.title = t(el.dataset.i18nTitle)));
    $('fHost').placeholder = t('ipPlaceholder');
    document.querySelectorAll('.lang-switch button').forEach((b) => b.classList.toggle('active', b.dataset.lang === lang));
    $('historyTitle').textContent = t('history', { n: HISTORY_MIN });
    render();
    renderLog();
  }

  // ---------- rendering ----------
  function render() {
    if (!state) return;
    const st = state.status;
    const pill = $('statusPill');
    pill.className = `pill ${st}`;
    $('statusText').textContent = t(`status_${st}`);
    $('demoPill').classList.toggle('hidden', !state.demo);
    $('refreshBtn').classList.toggle('spin', !!state.polling);

    const dev = state.device;
    $('deviceLabel').textContent = state.target ? `${dev ? dev.device + ' · ' : ''}${state.demo ? '127.0.0.1 (sim)' : state.target}` : '';
    $('updatedText').textContent = state.lastUpdate ? t('updated', { ago: ago(state.lastUpdate) }) : st === 'unconfigured' ? '' : t('never');

    $('welcome').classList.toggle('hidden', st !== 'unconfigured');

    // Banner: offline, or connecting before the first data arrives.
    const showBanner = st === 'offline' || (st === 'connecting' && !state.data);
    const banner = $('banner');
    banner.classList.toggle('hidden', !showBanner);
    banner.classList.toggle('connecting', st === 'connecting');
    $('bannerSpinner').classList.toggle('hidden', st !== 'connecting');
    $('bannerIcon').classList.toggle('hidden', st === 'connecting');
    $('retryBtn').classList.toggle('hidden', st === 'connecting');
    $('hints').classList.toggle('hidden', st === 'connecting');
    if (showBanner) {
      const target = state.demo ? '127.0.0.1 (sim)' : state.target;
      $('bannerTitle').textContent = t(st === 'offline' ? 'offlineTitle' : 'connectingTitle', { target });
      const err = state.lastError;
      $('bannerError').textContent = err ? `${t('err' + err.code) || ''} ${err.message}` : '';
      $('bannerError').classList.toggle('hidden', !err);
      updateRetryCountdown();
    }

    const hasData = !!state.data && st !== 'unconfigured';
    $('dashboard').classList.toggle('hidden', !hasData);
    const stale = hasData && st === 'offline';
    $('dashboard').classList.toggle('is-stale', stale);
    $('staleNote').classList.toggle('hidden', !stale);
    if (stale) $('staleNote').textContent = t('staleData', { ago: ago(state.lastUpdate) });
    if (hasData) renderData(state.data);
    renderChart();
  }

  function updateRetryCountdown() {
    if (!state || state.status !== 'offline') return;
    const el = $('bannerRetry');
    const parts = [];
    if (state.polling) parts.push(t('retrying'));
    else if (state.nextPollAt) parts.push(t('nextRetry', { s: Math.max(0, Math.ceil((state.nextPollAt - Date.now()) / 1000)) }));
    if (state.failures) parts.push(t('attempt', { n: state.failures }));
    el.textContent = parts.join(' · ');
  }

  function renderData(d) {
    // SOC
    const soc = d.soc;
    $('socValue').textContent = soc == null ? '—' : Math.round(soc);
    const ring = $('socRing');
    const C = 2 * Math.PI * 52;
    ring.style.strokeDasharray = C;
    ring.style.strokeDashoffset = C * (1 - Math.max(0, Math.min(100, soc || 0)) / 100);
    ring.style.stroke = soc == null ? 'var(--muted)' : soc < 15 ? 'var(--err)' : soc < 35 ? 'var(--warn)' : 'var(--ok)';
    $('socWh').textContent = d.batRemainingWh != null ? `${fmtWh(d.batRemainingWh)} ${t('of')} ${fmtWh(d.batRatedWh)}` : fmtWh(d.batRatedWh);
    const flags = [];
    if (d.chargeAllowed != null) flags.push(`<span class="flag ${d.chargeAllowed ? '' : 'off'}">${t(d.chargeAllowed ? 'chargeAllowed' : 'chargeBlocked')}</span>`);
    if (d.dischargeAllowed != null) flags.push(`<span class="flag ${d.dischargeAllowed ? '' : 'off'}">${t(d.dischargeAllowed ? 'dischargeAllowed' : 'dischargeBlocked')}</span>`);
    $('socFlags').innerHTML = flags.join('');

    // Battery power
    $('batPower').innerHTML = (d.batPowerEstimated && d.batPower != null ? '≈' : '') + fmtW(d.batPower);
    $('batEstimated').classList.toggle('hidden', !d.batPowerEstimated);
    const bs = d.batPower == null ? '' : d.batPower > 5 ? 'charging' : d.batPower < -5 ? 'discharging' : 'idle';
    $('batState').className = `state ${bs}`;
    $('batState').textContent = bs ? t(bs) : '';
    renderEta(d.eta, bs);

    // Grid / CT
    const ct = d.ct;
    if (ct && ct.state === 1) {
      $('gridPower').innerHTML = fmtW(ct.total);
      const gs = ct.total > 10 ? 'importing' : ct.total < -10 ? 'exporting' : 'balanced';
      $('gridState').className = `state ${gs}`;
      $('gridState').textContent = t(gs);
      $('gridPhases').innerHTML = [['A', ct.a], ['B', ct.b], ['C', ct.c]]
        .filter(([, v]) => v != null)
        .map(([n, v]) => `<span>${n}: ${esc(fmtWplain(v))}</span>`)
        .join('');
    } else {
      $('gridPower').innerHTML = '—';
      $('gridState').className = 'state';
      $('gridState').textContent = t(ct ? 'ctNotConnected' : 'ctUnavailable');
      $('gridPhases').innerHTML = '';
    }

    // PV
    if (d.hasPv) {
      $('pvPower').innerHTML = fmtW(d.pvPower);
      $('pvDetail').textContent = d.pvVoltage != null ? `${d.pvVoltage.toFixed(1)} V · ${(d.pvCurrent ?? 0).toFixed(1)} A` : '';
    } else {
      $('pvPower').innerHTML = '—';
      $('pvDetail').textContent = t('pvNotAvailable');
    }

    $('ongrid').textContent = fmtWplain(d.ongridPower);
    $('offgrid').textContent = fmtWplain(d.offgridPower);
    $('modeValue').textContent = d.mode ? (I18N[lang][`mode_${d.mode}`] ? t(`mode_${d.mode}`) : d.mode) : t('unknown');
    $('tempValue').innerHTML = d.batTemp == null ? '—' : `${d.batTemp.toFixed(1)}<small>°C</small>`;

    const tot = d.totals || {};
    $('totPv').textContent = fmtWh(tot.pvWh);
    $('totOut').textContent = fmtWh(tot.gridOutWh);
    $('totIn').textContent = fmtWh(tot.gridInWh);
    $('totLoad').textContent = fmtWh(tot.loadWh);

    const dev = state.device || {};
    $('devModel').textContent = dev.device || '—';
    $('devFw').textContent = dev.ver ?? '—';
    $('devAddr').textContent = state.demo ? '127.0.0.1 (sim)' : state.target || '—';
    const w = state.wifi;
    $('devWifi').textContent = w ? `${w.ssid || dev.wifi_name || '—'}${w.rssi != null ? ` · ${w.rssi} dBm` : ''}` : dev.wifi_name || '—';
    $('devLocalPort').textContent = state.localPort ?? '—';
  }

  const fmtDuration = (min) => {
    if (min >= 72 * 60) return t('dOnly', { d: Math.floor(min / 1440) });
    const h = Math.floor(min / 60);
    // Round to 5 min: the estimate is not more precise than that.
    const m = Math.round((min % 60) / 5) * 5;
    if (m === 60) return t('hm', { h: h + 1, m: 0 });
    return h ? t('hm', { h, m }) : t('mOnly', { m: Math.max(1, Math.round(min)) });
  };

  function renderEta(eta, batState) {
    const el = $('batEta');
    el.title = eta ? t('etaTitle', { p: fmtWplain(eta.avgPower) }) : '';
    if (eta) {
      el.className = 'eta';
      el.textContent = eta.kind === 'discharge' ? t('etaDischarge', { soc: eta.targetSoc, time: fmtDuration(eta.minutes) }) : t('etaCharge', { time: fmtDuration(eta.minutes) });
    } else {
      el.className = 'eta idle';
      el.textContent = batState === 'idle' ? t('etaIdle') : '';
    }
  }

  function pushHistory() {
    if (!state || state.status !== 'online' || !state.data || !state.lastUpdate) return;
    const last = history[history.length - 1];
    if (last && last.t === state.lastUpdate) return;
    const d = state.data;
    history.push({ t: state.lastUpdate, bat: d.batPower, grid: d.ct && d.ct.state === 1 ? d.ct.total : null, pv: d.hasPv ? d.pvPower : null });
    const cutoff = Date.now() - HISTORY_MIN * 60000;
    while (history.length && history[0].t < cutoff) history.shift();
  }

  function renderChart() {
    const svg = $('chart');
    const W = 600, H = 160, padL = 44, padR = 6, padT = 8, padB = 8;
    const now = Date.now();
    const t0 = now - HISTORY_MIN * 60000;
    const vals = history.flatMap((p) => [p.bat, p.grid, p.pv]).filter((v) => v != null);
    let max = Math.max(100, ...vals.map(Math.abs));
    max = Math.ceil(max / 100) * 100;
    const min = vals.some((v) => v < 0) ? -max : 0;
    const x = (tt) => padL + ((tt - t0) / (now - t0)) * (W - padL - padR);
    const y = (v) => padT + ((max - v) / (max - min)) * (H - padT - padB);
    const line = (key) => {
      let d = '';
      let pen = false;
      for (const p of history) {
        if (p[key] == null) { pen = false; continue; }
        d += `${pen ? 'L' : 'M'}${x(p.t).toFixed(1)},${y(p[key]).toFixed(1)}`;
        pen = true;
      }
      return d;
    };
    svg.innerHTML =
      `<line class="axis" x1="${padL}" y1="${padT}" x2="${padL}" y2="${H - padB}"/>` +
      (min < 0 ? `<line class="zero" x1="${padL}" y1="${y(0)}" x2="${W - padR}" y2="${y(0)}"/>` : '') +
      `<text x="${padL - 4}" y="${padT + 8}" text-anchor="end">${max}</text>` +
      `<text x="${padL - 4}" y="${y(0) + 3}" text-anchor="end">0</text>` +
      (min < 0 ? `<text x="${padL - 4}" y="${H - padB}" text-anchor="end">${min}</text>` : '') +
      `<path d="${line('grid')}" stroke="var(--grid)"/>` +
      `<path d="${line('pv')}" stroke="var(--pv)"/>` +
      `<path d="${line('bat')}" stroke="var(--bat)"/>`;
  }

  // ---------- log ----------
  function renderLog() {
    const pre = $('logPre');
    pre.innerHTML = logLines
      .slice(-150)
      .map((l) => `<span class="l-${l.level}">${new Date(l.t).toLocaleTimeString()} [${l.level}] ${esc(l.message)}</span>`)
      .join('\n');
    pre.scrollTop = pre.scrollHeight;
  }

  // ---------- settings drawer ----------
  const isIPv4 = (s) => /^(25[0-5]|2[0-4]\d|1?\d?\d)(\.(25[0-5]|2[0-4]\d|1?\d?\d)){3}$/.test(s);

  function openSettings(focusIp = false) {
    $('fDemo').checked = settings.demo;
    $('fHost').value = settings.host;
    $('fPort').value = settings.port;
    $('fLocalPort').value = settings.localPort;
    $('fPoll').value = settings.pollSec;
    $('fTimeout').value = settings.timeoutSec;
    $('fReserve').value = settings.reserveSoc;
    $('ipError').classList.add('hidden');
    $('fHost').classList.remove('invalid');
    syncDemoFields();
    $('overlay').classList.remove('hidden');
    $('drawer').classList.remove('hidden');
    if (focusIp) setTimeout(() => $('fHost').focus(), 50);
  }
  function closeSettings() {
    $('overlay').classList.add('hidden');
    $('drawer').classList.add('hidden');
  }
  function syncDemoFields() {
    $('realFields').disabled = $('fDemo').checked;
  }

  async function saveSettings(e) {
    e.preventDefault();
    const demo = $('fDemo').checked;
    const host = $('fHost').value.trim();
    if (!demo && host && !isIPv4(host)) {
      $('ipError').classList.remove('hidden');
      $('fHost').classList.add('invalid');
      $('fHost').focus();
      return;
    }
    settings = await api.saveSettings({
      demo,
      host,
      port: $('fPort').value,
      localPort: $('fLocalPort').value.trim() || 'auto',
      pollSec: $('fPoll').value,
      timeoutSec: $('fTimeout').value,
      reserveSoc: $('fReserve').value,
      lang,
    });
    history.length = 0;
    closeSettings();
  }

  async function runDiscovery() {
    const btn = $('discoverBtn');
    btn.disabled = true;
    $('discoverStatus').textContent = t('discovering');
    $('foundList').innerHTML = '';
    const res = await api.discover();
    btn.disabled = false;
    if (!res.ok) {
      $('discoverStatus').textContent = res.error;
      return;
    }
    $('discoverStatus').textContent = res.devices.length ? '' : t('discoverNone');
    $('foundList').innerHTML = res.devices
      .map(
        (d, i) =>
          `<li><div><b>${esc(d.model)}</b> ${d.simulated ? `<span class="muted">(${t('simulated')})</span>` : ''}<br><span class="muted">${esc(d.host)}:${d.port} · fw ${esc(d.firmware)} · ${esc(d.ble_mac || '')}</span></div>` +
          `<button type="button" class="btn" data-idx="${i}">${t('discoverUse')}</button></li>`
      )
      .join('');
    $('foundList').querySelectorAll('button[data-idx]').forEach((b) =>
      b.addEventListener('click', () => {
        const d = res.devices[Number(b.dataset.idx)];
        if (d.simulated) {
          $('fDemo').checked = true;
          syncDemoFields();
        } else {
          $('fHost').value = d.host;
          $('fPort').value = d.port;
        }
      })
    );
  }

  // ---------- wiring ----------
  async function init() {
    const boot = await api.init();
    settings = boot.settings;
    lang = settings.lang;
    state = boot.state;
    logLines = boot.log;
    applyLang();

    api.onState((s) => {
      state = s;
      pushHistory();
      render();
    });
    api.onLog((l) => {
      logLines.push(l);
      if (logLines.length > 300) logLines.shift();
      renderLog();
    });

    document.querySelectorAll('.lang-switch button').forEach((b) =>
      b.addEventListener('click', async () => {
        lang = b.dataset.lang;
        settings.lang = await api.setLang(lang);
        applyLang();
      })
    );
    $('refreshBtn').addEventListener('click', () => api.retry());
    $('retryBtn').addEventListener('click', () => api.retry());
    $('settingsBtn').addEventListener('click', () => openSettings());
    $('bannerSettings').addEventListener('click', () => openSettings(true));
    $('welcomeIp').addEventListener('click', () => openSettings(true));
    $('welcomeDiscover').addEventListener('click', () => {
      openSettings();
      runDiscovery();
    });
    $('welcomeDemo').addEventListener('click', async () => {
      settings = await api.saveSettings({ ...settings, demo: true });
    });
    $('discoverBtn').addEventListener('click', runDiscovery);
    $('fDemo').addEventListener('change', syncDemoFields);
    $('settingsForm').addEventListener('submit', saveSettings);
    $('cancelBtn').addEventListener('click', closeSettings);
    $('overlay').addEventListener('click', closeSettings);
    document.addEventListener('keydown', (e) => e.key === 'Escape' && closeSettings());
    $('openLog').addEventListener('click', (e) => {
      e.preventDefault();
      api.openLog();
    });

    // Ticks "updated Xs ago", the retry countdown and the chart's time axis.
    setInterval(() => {
      if (!state) return;
      if (state.lastUpdate) $('updatedText').textContent = t('updated', { ago: ago(state.lastUpdate) });
      updateRetryCountdown();
      if (state.status === 'offline' && state.data) $('staleNote').textContent = t('staleData', { ago: ago(state.lastUpdate) });
    }, 1000);
    setInterval(renderChart, 5000);
  }

  init();
})();
