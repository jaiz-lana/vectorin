// Optional AI Vector Assistant UI & settings controller.
// All API keys and requests stay on the local Rust backend (/api/ai/*).
import { toSVG } from './export.js';
import { parseSVG, sanitizeSVG } from './svg_parse.js';
import { $, button, check, h, lang, seg, select, t } from './ui.js';

const hex = (c) => '#' + c.slice(0, 3).map((v) => v.toString(16).padStart(2, '0')).join('');
const unhex = (s) => {
  const c = (s || '').replace('#', '');
  if (c.length === 3) return [parseInt(c[0] + c[0], 16), parseInt(c[1] + c[1], 16), parseInt(c[2] + c[2], 16)];
  if (c.length >= 6) return [parseInt(c.slice(0, 2), 16), parseInt(c.slice(2, 4), 16), parseInt(c.slice(4, 6), 16)];
  return [0, 0, 0];
};

export function createAIController({ api, S, E, exportOpts, ensureCanvas, applyTraceOptions, toast, render, openSettings, ask }) {
  let config = null;
  let skill = 'generate';
  let lastResult = null;
  let running = false;
  let previewUrl = null;

  function setPreviewUrl(svgText) {
    if (previewUrl) {
      URL.revokeObjectURL(previewUrl);
      previewUrl = null;
    }
    const safe = sanitizeSVG(svgText);
    previewUrl = URL.createObjectURL(new Blob([safe], { type: 'image/svg+xml;charset=utf-8' }));
    return previewUrl;
  }

  async function refreshConfig() {
    try {
      const r = await api('ai/config');
      config = await r.json();
      const btn = $('btnAI');
      if (btn) btn.hidden = !config.enabled;
    } catch (e) {
      console.info('AI config unavailable:', e.message);
    }
    return config;
  }

  function renderSettingsSection(container) {
    if (!config) return;
    const presets = config.presets || [];
    const currentPreset = presets.find((p) => p.id === config.provider) || presets[0];

    const providerSel = select(
      'aiProvider',
      presets.map((p) => [p.id, p.label]),
      config.provider,
      (v) => {
        const p = presets.find((x) => x.id === v);
        config.provider = v;
        if (p) {
          config.baseUrl = p.defaultBaseUrl;
          config.model = p.defaultModel;
        }
        renderSettingsSection(container);
      }
    );

    const baseUrlInput = h('input', {
      type: 'text',
      dir: 'ltr',
      placeholder: currentPreset?.defaultBaseUrl || 'https://api.openai.com/v1',
      value: config.baseUrl || currentPreset?.defaultBaseUrl || '',
      oninput: (e) => { config.baseUrl = e.target.value; },
    });

    const modelInput = h('input', {
      type: 'text',
      dir: 'ltr',
      placeholder: currentPreset?.defaultModel || '',
      value: config.model || currentPreset?.defaultModel || '',
      oninput: (e) => { config.model = e.target.value; },
    });

    const keyInput = h('input', {
      type: 'password',
      dir: 'ltr',
      autocomplete: 'off',
      placeholder: config.hasKey ? `${t('aiKeySaved')}${config.maskedKey}` : 'sk-...',
    });

    const statusEl = h('p', { class: 'hint ai-status', role: 'status' }, '');

    const saveCfg = async (clearKey = false) => {
      const payload = {
        enabled: !!config.enabled,
        provider: config.provider,
        baseUrl: baseUrlInput.value.trim(),
        model: modelInput.value.trim(),
        clearKey,
      };
      if (keyInput.value.trim() && !clearKey) payload.apiKey = keyInput.value.trim();
      const r = await api('ai/config', JSON.stringify(payload), 'application/json');
      config = await r.json();
      keyInput.value = '';
      const btn = $('btnAI');
      if (btn) btn.hidden = !config.enabled;
      statusEl.textContent = t('aiSavedOk');
      toast(t('aiSavedOk'));
      renderSettingsSection(container);
    };

    const chips = h(
      'div',
      { class: 'row ai-chips', dir: 'ltr' },
      ...(currentPreset?.suggestedModels || []).map((m) =>
        button('aim:' + m, m, () => {
          config.model = m;
          modelInput.value = m;
        })
      )
    );

    const block = h(
      'div',
      { class: 'ai-settings-block' },
      h('h3', {}, t('aiTitle')),
      check('aiEnable', !!config.enabled, (v) => { config.enabled = v; }, 'aiEnable'),
      h('p', { class: 'hint' }, t('aiHint')),
      providerSel,
      h('label', { class: 'field' }, t('aiBaseUrl'), baseUrlInput),
      h('label', { class: 'field' }, t('aiModel'), modelInput),
      chips,
      h('label', { class: 'field' }, t('aiApiKey'), keyInput),
      config.hasKey ? h('p', { class: 'hint' }, config.keyStorage === 'keyring' ? t('aiKeyInKeyring') : t('aiKeyInFile')) : null,
      h(
        'div',
        { class: 'row' },
        button('aiSave', t('aiSave'), () => saveCfg(false), { class: 'primary' }),
        button('aiTest', t('aiTest'), async () => {
          statusEl.textContent = t('aiTesting');
          try {
            await saveCfg(false);
            const r = await api('ai/test', '{}', 'application/json');
            const res = await r.json();
            statusEl.textContent = `${res.ok ? '✓' : '✗'} ${res.message} (${res.latencyMs} ms)`;
          } catch (e) {
            statusEl.textContent = `✗ ${e.message}`;
          }
        }),
        config.hasKey ? button('aiClear', t('aiClearKey'), () => saveCfg(true)) : null
      ),
      statusEl
    );

    const existing = container.querySelector('.ai-settings-block');
    if (existing) existing.replaceWith(block);
    else container.append(block);
  }

  function currentCanvasPreviewBase64() {
    if (!S.img?.canvas) return null;
    const maxDim = 640;
    const k = Math.min(1, maxDim / Math.max(S.img.w, S.img.h));
    const w = Math.max(1, Math.round(S.img.w * k));
    const hh = Math.max(1, Math.round(S.img.h * k));
    const c = document.createElement('canvas');
    c.width = w;
    c.height = hh;
    const ctx = c.getContext('2d');
    ctx.drawImage(S.img.canvas, 0, 0, w, hh);
    const dataUrl = c.toDataURL('image/png');
    return dataUrl.split(',')[1] || null;
  }

  function currentSvgString() {
    if (!S.vec) return null;
    const objects = E.sel.size ? E.chosen : E.objects;
    return toSVG({ w: S.vec.w, h: S.vec.h, objects }, exportOpts(S.vec));
  }

  function applyParsedSvg(svgText, replaceAll) {
    const parsed = parseSVG(svgText);
    if (!parsed.objects.length) throw new Error('No vector shapes found in SVG.');
    if (!S.vec || replaceAll) {
      ensureCanvas(parsed.w, parsed.h);
      const objects = parsed.objects.map((o, idx) => ({ ...o, id: idx + 1 }));
      E.commit(objects, new Set());
    } else {
      const ids = [];
      for (const o of parsed.objects) ids.push(E.add(o));
      E.select(ids);
    }
    toast(t('aiApplied'));
    render();
    $('aiWin').close();
  }

  function applyPaletteMapping(mapping) {
    if (!mapping || typeof mapping !== 'object') return;
    const lowerMap = new Map(Object.entries(mapping).map(([k, v]) => [k.toLowerCase(), v]));
    for (const [oldHex, newHex] of lowerMap.entries()) {
      const ids = new Set(E.objects.filter((o) => o.color && hex(o.color).toLowerCase() === oldHex).map((o) => o.id));
      if (ids.size) E.recolor(ids, unhex(newHex));
    }
    toast(t('aiApplied'));
    render();
    $('aiWin').close();
  }

  function renderDialog() {
    const box = $('aiBox');
    if (!box) return;
    if (!config?.enabled) {
      box.replaceChildren(
        h('p', { class: 'hint' }, t('aiDisabledNotice')),
        h('div', { class: 'row end' }, button('aiGoSettings', t('aiOpenSettings'), () => { $('aiWin').close(); openSettings(); }, { class: 'primary' }))
      );
      return;
    }

    const promptEl = h('textarea', {
      id: 'aiPrompt',
      rows: 4,
      dir: 'auto',
      placeholder: t('aiPromptPlaceholder'),
      value: lastResult?._prompt || '',
    });

    const resultBox = h('div', { class: 'ai-result' });
    if (lastResult) {
      if (lastResult.summary) resultBox.append(h('p', { class: 'ai-summary' }, lastResult.summary));
      if (lastResult.svg) {
        let preview;
        try {
          const url = setPreviewUrl(lastResult.svg);
          preview = h('div', { class: 'ai-preview' }, h('img', { src: url, alt: t('aiSkillGenerate') }));
        } catch (e) {
          preview = h('p', { class: 'hint' }, t('failed') + e.message);
        }
        resultBox.append(
          preview,
          h(
            'div',
            { class: 'row end' },
            button('aiInsert', t('aiApplyInsert'), () => { try { applyParsedSvg(lastResult.svg, false); } catch (e) { toast(t('failed') + e.message); } }),
            button('aiReplace', t('aiApplyReplace'), () => { try { applyParsedSvg(lastResult.svg, true); } catch (e) { toast(t('failed') + e.message); } }, { class: 'primary' })
          )
        );
      }
      if (lastResult.palette?.length) {
        resultBox.append(
          h('div', { class: 'swatches' }, ...lastResult.palette.map((c) => h('span', { class: 'ai-swatch', style: `background:${c}`, title: c }))),
          lastResult.mapping
            ? h('div', { class: 'row end' }, button('aiApplyPal', t('aiApplyPalette'), () => applyPaletteMapping(lastResult.mapping), { class: 'primary' }))
            : null
        );
      }
      if (lastResult.options) {
        resultBox.append(
          h('pre', { dir: 'ltr' }, JSON.stringify(lastResult.options, null, 2)),
          h('div', { class: 'row end' }, button('aiApplyTr', t('aiApplyTrace'), () => {
            applyTraceOptions(lastResult.options);
            toast(t('aiApplied'));
            $('aiWin').close();
          }, { class: 'primary' }))
        );
      }
    }

    const runBtn = button(
      'aiRun',
      running ? t('aiRunning') : t('aiRun'),
      async () => {
        if (running) return;
        const prompt = promptEl.value.trim();
        if (skill === 'trace_advisor' && !S.img) return toast(t('aiNeedImage'));
        if (skill === 'palette' && !E.objects.some((o) => o.color)) return toast(t('aiNeedColors'));
        const req = { skill, prompt, lang };
        if (skill === 'edit') req.svg = currentSvgString();
        if (skill === 'palette') req.colors = [...new Set(E.objects.filter((o) => o.color).map((o) => hex(o.color)))];
        if (skill === 'trace_advisor') {
          const isLocalCustom = config.provider === 'custom' && /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])/i.test(config.baseUrl || '');
          if (!isLocalCustom && ask) {
            const ok = await ask(t('aiVisionConfirm').replace('{provider}', config.provider), t('aiVisionSend'));
            if (!ok) return;
          }
          req.imageBase64 = currentCanvasPreviewBase64();
          req.imageMime = 'image/png';
        }
        running = true;
        renderDialog();
        try {
          const r = await api('ai/vector', JSON.stringify(req), 'application/json');
          const res = await r.json();
          lastResult = { ...res, _prompt: prompt };
        } catch (e) {
          toast(t('failed') + e.message);
        } finally {
          running = false;
          renderDialog();
        }
      },
      { class: 'primary', disabled: running }
    );

    box.replaceChildren(
      seg(
        'aiSkill',
        [
          ['generate', 'aiSkillGenerate'],
          ['edit', 'aiSkillEdit'],
          ['palette', 'aiSkillPalette'],
          ['trace_advisor', 'aiSkillAdvisor'],
        ],
        skill,
        (v) => { skill = v; lastResult = null; renderDialog(); }
      ),
      h('p', { class: 'hint', dir: 'ltr' }, `${config.provider} · ${config.model}`),
      promptEl,
      h('div', { class: 'row end' }, runBtn),
      resultBox
    );
  }

  async function openDialog() {
    await refreshConfig();
    renderDialog();
    $('aiWin').showModal();
  }

  return { refreshConfig, renderSettingsSection, renderDialog, openDialog };
}
