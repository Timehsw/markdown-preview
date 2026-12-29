(() => {
  'use strict';

  // ==================== State ====================
  const state = {
    version: '0.1.0',
    theme: 'github',
    viewMode: 'split',
    tocVisible: true,
    recentFiles: [],
    filePath: null,
    fileName: '欢迎使用 MarkLite.md',
    dirty: false,
    renderSeq: 0,
    toc: [],
    lineCount: 1,
    wordCount: 0,
    hasMermaid: false,
    mermaidReady: false,
    mermaidLoading: false,
    mermaidCache: new Map(),      // `${theme}:${hash(code)}` -> svgString
    mermaidLastGood: new Map(),   // blockIdx -> svgString
    latestUpdate: null,
    smokeTest: false,
    syncLock: null,               // 'editor' | 'preview' | null
    syncTimer: null,
    renderTimer: null,
    mermaidTimer: null,
    lbScale: 1,
    lbX: 0,
    lbY: 0,
  };

  // ==================== Elements ====================
  const el = {
    body: document.body,
    btnNew: document.getElementById('btn-new'),
    btnOpen: document.getElementById('btn-open'),
    btnRecent: document.getElementById('btn-recent'),
    recentMenu: document.getElementById('recent-menu'),
    btnSave: document.getElementById('btn-save'),
    btnSaveAs: document.getElementById('btn-save-as'),
    dirtyDot: document.getElementById('dirty-dot'),
    docName: document.getElementById('doc-name'),
    btnToc: document.getElementById('btn-toc'),
    btnUpdate: document.getElementById('btn-update'),
    updateDot: document.getElementById('update-dot'),
    updateLabel: document.getElementById('update-label'),
    workspace: document.getElementById('workspace'),
    tocPane: document.getElementById('toc-pane'),
    tocCount: document.getElementById('toc-count'),
    tocList: document.getElementById('toc-list'),
    editorPane: document.getElementById('editor-pane'),
    editorGutter: document.getElementById('editor-gutter'),
    editor: document.getElementById('editor'),
    splitter: document.getElementById('splitter'),
    previewPane: document.getElementById('preview-pane'),
    previewScroll: document.getElementById('preview-scroll'),
    previewContent: document.getElementById('preview-content'),
    stPath: document.getElementById('st-path'),
    stCursor: document.getElementById('st-cursor'),
    stStats: document.getElementById('st-stats'),
    stTheme: document.getElementById('st-theme'),
    // Lightbox
    lightbox: document.getElementById('lightbox'),
    lightboxScale: document.getElementById('lightbox-scale'),
    lightboxStage: document.getElementById('lightbox-stage'),
    lightboxContent: document.getElementById('lightbox-content'),
    lbZoomOut: document.getElementById('lb-zoom-out'),
    lbZoomReset: document.getElementById('lb-zoom-reset'),
    lbZoomIn: document.getElementById('lb-zoom-in'),
    lbClose: document.getElementById('lb-close'),
    // Update Modal
    updModal: document.getElementById('update-modal'),
    updTitle: document.getElementById('upd-title'),
    updClose: document.getElementById('upd-close'),
    updBody: document.getElementById('upd-body'),
    updProgressWrap: document.getElementById('upd-progress-wrap'),
    updProgressBar: document.getElementById('upd-progress-bar'),
    updProgressText: document.getElementById('upd-progress-text'),
    updBtnSecondary: document.getElementById('upd-btn-secondary'),
    updBtnPrimary: document.getElementById('upd-btn-primary'),
    // Toast
    toast: document.getElementById('toast'),
  };

  function post(payload) {
    if (window.ipc && typeof window.ipc.postMessage === 'function') {
      window.ipc.postMessage(JSON.stringify(payload));
    }
  }

  let toastTimer = null;
  function showToast(message, kind = 'info') {
    el.toast.textContent = message;
    el.toast.className = 'toast' + (kind === 'error' ? ' error' : '');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.toast.classList.add('hidden'), 2800);
  }

  function hashStr(str) {
    let h = 2166136261 >>> 0;
    for (let i = 0; i < str.length; i++) {
      h ^= str.charCodeAt(i);
      h = Math.imul(h, 16777619) >>> 0;
    }
    return h.toString(16);
  }

  function escapeHtml(s) {
    return String(s)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  // ==================== Theme / View / TOC Config ====================
  function applyTheme(theme, persist = false) {
    state.theme = theme === 'paper' ? 'paper' : 'github';
    el.body.classList.toggle('theme-github', state.theme === 'github');
    el.body.classList.toggle('theme-paper', state.theme === 'paper');
    document.querySelectorAll('[data-theme]').forEach((btn) => {
      btn.classList.toggle('active', btn.dataset.theme === state.theme);
    });
    el.stTheme.textContent = state.theme === 'paper' ? '纸质风格' : 'GitHub 风格';
    if (persist) post({ cmd: 'set_config', theme: state.theme });
    if (state.hasMermaid && state.mermaidReady) {
      configureMermaidTheme();
      scheduleMermaidRender(20);
    }
  }

  function applyViewMode(mode, persist = false) {
    if (!['split', 'preview', 'edit'].includes(mode)) mode = 'split';
    state.viewMode = mode;
    el.body.classList.toggle('view-split', mode === 'split');
    el.body.classList.toggle('view-preview', mode === 'preview');
    el.body.classList.toggle('view-edit', mode === 'edit');
    document.querySelectorAll('[data-view]').forEach((btn) => {
      btn.classList.toggle('active', btn.dataset.view === mode);
    });
    if (persist) post({ cmd: 'set_config', view_mode: mode });
  }

  function applyTocVisible(visible, persist = false) {
    state.tocVisible = !!visible;
    el.body.classList.toggle('toc-open', state.tocVisible);
    el.btnToc.classList.toggle('active', state.tocVisible);
    if (persist) post({ cmd: 'set_config', toc_visible: state.tocVisible });
  }

  function updateDocHeader() {
    el.docName.textContent = state.fileName || '未命名.md';
    el.dirtyDot.classList.toggle('hidden', !state.dirty);
    el.stPath.textContent = state.filePath || '内置示例 / 未保存文档';
  }

  function setDirty(dirty) {
    if (state.dirty !== dirty) {
      state.dirty = dirty;
      el.dirtyDot.classList.toggle('hidden', !dirty);
      post({ cmd: 'set_dirty', dirty });
    }
  }

  function updateRecentMenu() {
    const list = state.recentFiles || [];
    if (!list.length) {
      el.recentMenu.innerHTML = '<div class="dropdown-empty">暂无最近打开的文件</div>';
      return;
    }
    el.recentMenu.innerHTML = '';
    for (const p of list) {
      const name = p.split(/[\\/]/).pop() || p;
      const btn = document.createElement('button');
      btn.className = 'dropdown-item';
      btn.innerHTML = `<span class="dropdown-item-name">${escapeHtml(name)}</span><span class="dropdown-item-path">${escapeHtml(p)}</span>`;
      btn.addEventListener('click', () => {
        el.recentMenu.classList.add('hidden');
        post({ cmd: 'open_recent', path: p, dirty: state.dirty });
      });
      el.recentMenu.appendChild(btn);
    }
  }

  // ==================== Gutter & Cursor ====================
  function updateGutter() {
    const text = el.editor.value;
    let lines = 1;
    for (let i = 0; i < text.length; i++) {
      if (text.charCodeAt(i) === 10) lines++;
    }
    state.lineCount = lines;
    // Build fast line numbers string
    const existing = el.editorGutter.dataset.lines ? Number(el.editorGutter.dataset.lines) : 0;
    if (existing !== lines) {
      let buf = '';
      for (let i = 1; i <= lines; i++) {
        buf += i + '\n';
      }
      el.editorGutter.textContent = buf;
      el.editorGutter.dataset.lines = String(lines);
    }
    el.editorGutter.scrollTop = el.editor.scrollTop;
  }

  function updateCursorStatus() {
    const pos = el.editor.selectionStart || 0;
    const before = el.editor.value.slice(0, pos);
    const lines = before.split('\n');
    const row = lines.length;
    const col = lines[lines.length - 1].length + 1;
    el.stCursor.textContent = `第 ${row} 行, 第 ${col} 列`;
  }

  function getEditorLineHeight() {
    const cs = getComputedStyle(el.editor);
    return parseFloat(cs.lineHeight) || 22.275;
  }

  // ==================== Render Pipeline ====================
  function requestRender(immediate = false) {
    clearTimeout(state.renderTimer);
    const run = () => {
      state.renderSeq += 1;
      post({ cmd: 'render', id: state.renderSeq, markdown: el.editor.value });
    };
    if (immediate) run();
    else state.renderTimer = setTimeout(run, 16);
  }

  function renderToc(toc) {
    state.toc = toc || [];
    el.tocCount.textContent = String(state.toc.length);
    if (!state.toc.length) {
      el.tocList.innerHTML = '<div class="toc-empty">当前文档暂无标题<br/>使用 # 生成目录层级</div>';
      return;
    }
    const frag = document.createDocumentFragment();
    for (const item of state.toc) {
      const btn = document.createElement('button');
      btn.className = `toc-item toc-lvl-${item.level}`;
      btn.dataset.targetId = item.id;
      btn.dataset.line = String(item.line);
      btn.title = item.text;
      btn.textContent = item.text;
      btn.addEventListener('click', () => jumpToHeading(item));
      frag.appendChild(btn);
    }
    el.tocList.innerHTML = '';
    el.tocList.appendChild(frag);
    updateActiveTocItem();
  }

  function jumpToHeading(item) {
    // 1. Highlight TOC immediately
    el.tocList.querySelectorAll('.toc-item').forEach((n) => {
      n.classList.toggle('active', n.dataset.targetId === item.id);
    });

    // 2. Scroll preview smoothly to heading
    const heading = document.getElementById(item.id);
    if (heading && state.viewMode !== 'edit') {
      acquireSyncLock('preview', 500);
      const top = Math.max(0, heading.offsetTop - 20);
      el.previewScroll.scrollTo({ top, behavior: 'smooth' });
      heading.classList.remove('heading-flash');
      void heading.offsetWidth;
      heading.classList.add('heading-flash');
    }

    // 3. Scroll editor to corresponding line
    if (item.line > 0 && state.viewMode !== 'preview') {
      const lineIdx = item.line - 1;
      const lines = el.editor.value.split('\n');
      let charOffset = 0;
      for (let i = 0; i < Math.min(lineIdx, lines.length); i++) {
        charOffset += lines[i].length + 1;
      }
      el.editor.setSelectionRange(charOffset, charOffset);
      const lh = getEditorLineHeight();
      el.editor.scrollTop = Math.max(0, lineIdx * lh - 28);
      el.editorGutter.scrollTop = el.editor.scrollTop;
      updateCursorStatus();
    }
  }

  function updateActiveTocItem() {
    if (!state.toc.length) return;
    const scrollTop = el.previewScroll.scrollTop + 42;
    let activeId = state.toc[0].id;
    for (const item of state.toc) {
      const node = document.getElementById(item.id);
      if (node && node.offsetTop <= scrollTop) {
        activeId = item.id;
      }
    }
    el.tocList.querySelectorAll('.toc-item').forEach((n) => {
      n.classList.toggle('active', n.dataset.targetId === activeId);
    });
  }

  function enhanceRenderedDom() {
    // 1. Add copy buttons to code blocks
    el.previewContent.querySelectorAll('.code-block').forEach((wrap) => {
      if (wrap.querySelector('.code-copy-btn')) return;
      const btn = document.createElement('button');
      btn.className = 'code-copy-btn';
      btn.textContent = '复制';
      btn.addEventListener('click', (e) => {
        e.stopPropagation();
        const code = wrap.querySelector('code')?.innerText || '';
        navigator.clipboard?.writeText(code).then(() => {
          btn.textContent = '已复制';
          btn.classList.add('copied');
          setTimeout(() => {
            btn.textContent = '复制';
            btn.classList.remove('copied');
          }, 1400);
        });
      });
      wrap.appendChild(btn);
    });

    // 2. Intercept links cleanly so preview never navigates the app shell to a 404
    el.previewContent.querySelectorAll('a').forEach((a) => {
      a.addEventListener('click', (e) => {
        const href = (a.getAttribute('href') || '').trim();
        if (!href) {
          e.preventDefault();
          return;
        }
        if (href.startsWith('#')) {
          e.preventDefault();
          const targetId = decodeURIComponent(href.slice(1));
          const target = document.getElementById(targetId);
          if (target) {
            acquireSyncLock('preview', 500);
            el.previewScroll.scrollTo({ top: Math.max(0, target.offsetTop - 20), behavior: 'smooth' });
          }
          return;
        }
        const lower = href.toLowerCase();
        if (
          (lower.startsWith('http://') || lower.startsWith('https://')) &&
          !lower.startsWith('http://app.localhost') &&
          !lower.startsWith('https://app.localhost')
        ) {
          e.preventDefault();
          post({ cmd: 'open_external', url: href });
          return;
        }
        e.preventDefault();
      });
    });

    // 3. Attach image error fallback & lightbox click
    el.previewContent.querySelectorAll('img').forEach((img) => {
      img.addEventListener('error', () => {
        const badge = document.createElement('span');
        badge.className = 'img-error';
        const label = img.alt || img.getAttribute('src') || '图片';
        badge.textContent = `⚠ 图片无法加载：${label}`;
        img.replaceWith(badge);
      });
      img.addEventListener('click', (e) => {
        e.stopPropagation();
        openImageLightbox(img.src, img.alt);
      });
    });

    // 3. Synchronously paint cached Mermaid SVGs to eliminate flicker!
    el.previewContent.querySelectorAll('.mermaid-block').forEach((block, idx) => {
      const pre = block.querySelector('.mermaid-source');
      if (!pre) return;
      const code = pre.textContent || '';
      const key = `${state.theme}:${hashStr(code)}`;
      if (state.mermaidCache.has(key)) {
        block.innerHTML = state.mermaidCache.get(key);
        block.dataset.renderedKey = key;
        attachMermaidClick(block);
      } else if (state.mermaidLastGood.has(idx)) {
        block.dataset.fallbackIdx = String(idx);
      }
    });
  }

  // ==================== Offline Mermaid Lazy Loader & Renderer ====================
  function ensureMermaidLoaded(callback) {
    if (state.mermaidReady && window.mermaid) {
      callback();
      return;
    }
    if (state.mermaidLoading) return;
    state.mermaidLoading = true;
    const s = document.createElement('script');
    s.src = '/mermaid.min.js';
    s.async = true;
    s.onload = () => {
      state.mermaidLoading = false;
      state.mermaidReady = true;
      configureMermaidTheme();
      callback();
    };
    s.onerror = () => {
      state.mermaidLoading = false;
      showToast('离线 Mermaid 引擎加载失败', 'error');
    };
    document.head.appendChild(s);
  }

  function configureMermaidTheme() {
    if (!window.mermaid) return;
    if (state.theme === 'paper') {
      window.mermaid.initialize({
        startOnLoad: false,
        securityLevel: 'loose',
        theme: 'base',
        themeVariables: {
          background: '#f5efe3',
          primaryColor: '#efe5d2',
          primaryTextColor: '#3a2a1c',
          primaryBorderColor: '#9c7b52',
          lineColor: '#6b5335',
          secondaryColor: '#e7dac2',
          tertiaryColor: '#faf5ea',
          fontFamily: '"Georgia", "Microsoft YaHei", serif',
        },
      });
    } else {
      window.mermaid.initialize({
        startOnLoad: false,
        securityLevel: 'loose',
        theme: 'default',
        themeVariables: {
          fontFamily: '"Segoe UI", "Microsoft YaHei", sans-serif',
        },
      });
    }
  }

  function attachMermaidClick(block) {
    block.onclick = () => {
      const svg = block.querySelector('svg');
      if (svg) openSvgLightbox(svg.outerHTML);
    };
  }

  let mermaidRenderId = 0;
  function scheduleMermaidRender(delay = 140) {
    clearTimeout(state.mermaidTimer);
    state.mermaidTimer = setTimeout(() => {
      const blocks = Array.from(el.previewContent.querySelectorAll('.mermaid-block'));
      if (!blocks.length) return;
      ensureMermaidLoaded(async () => {
        for (let i = 0; i < blocks.length; i++) {
          const block = blocks[i];
          const pre = block.querySelector('.mermaid-source');
          if (!pre) continue; // Already rendered from cache
          const code = (pre.textContent || '').trim();
          if (!code) continue;
          const key = `${state.theme}:${hashStr(code)}`;
          if (state.mermaidCache.has(key)) {
            block.innerHTML = state.mermaidCache.get(key);
            block.dataset.renderedKey = key;
            attachMermaidClick(block);
            continue;
          }
          try {
            const rid = `ml-mmd-${++mermaidRenderId}`;
            const { svg } = await window.mermaid.render(rid, code);
            state.mermaidCache.set(key, svg);
            state.mermaidLastGood.set(i, svg);
            // Only write if block is still connected in current DOM
            if (block.isConnected) {
              block.innerHTML = svg;
              block.dataset.renderedKey = key;
              attachMermaidClick(block);
            }
          } catch (err) {
            if (block.isConnected) {
              if (state.mermaidLastGood.has(i)) {
                block.innerHTML =
                  state.mermaidLastGood.get(i) +
                  '<span class="mermaid-error-badge">语法待完善，暂保留上次图形</span>';
                attachMermaidClick(block);
              } else {
                const badge = document.createElement('span');
                badge.className = 'mermaid-error-badge';
                badge.textContent = '流程图语法有误';
                block.appendChild(badge);
              }
            }
          }
        }
      });
    }, delay);
  }

  // ==================== Bidirectional Scroll Sync ====================
  function acquireSyncLock(source, ms = 120) {
    state.syncLock = source;
    clearTimeout(state.syncTimer);
    state.syncTimer = setTimeout(() => {
      state.syncLock = null;
    }, ms);
  }

  function syncPreviewToEditor() {
    if (state.viewMode !== 'split') return;
    if (state.syncLock === 'preview') return;
    acquireSyncLock('editor', 100);

    const ed = el.editor;
    const maxEd = ed.scrollHeight - ed.clientHeight;
    const maxPr = el.previewScroll.scrollHeight - el.previewScroll.clientHeight;
    if (maxEd <= 0 || maxPr <= 0) return;

    const lh = getEditorLineHeight();
    const topLine = Math.max(1, ed.scrollTop / lh + 1);
    const anchors = getLineAnchors();
    if (anchors.length >= 2) {
      let target = 0;
      if (topLine <= anchors[0].line) {
        target = 0;
      } else if (topLine >= anchors[anchors.length - 1].line) {
        target = maxPr;
      } else {
        for (let i = 0; i < anchors.length - 1; i++) {
          const a = anchors[i];
          const b = anchors[i + 1];
          if (topLine >= a.line && topLine <= b.line) {
            const ratio = (topLine - a.line) / Math.max(1, b.line - a.line);
            target = a.top + ratio * (b.top - a.top);
            break;
          }
        }
      }
      el.previewScroll.scrollTop = Math.max(0, Math.min(maxPr, target));
    } else {
      el.previewScroll.scrollTop = (ed.scrollTop / maxEd) * maxPr;
    }
    updateActiveTocItem();
  }

  function syncEditorToPreview() {
    updateActiveTocItem();
    if (state.viewMode !== 'split') return;
    if (state.syncLock === 'editor') return;
    acquireSyncLock('preview', 100);

    const ed = el.editor;
    const maxEd = ed.scrollHeight - ed.clientHeight;
    const maxPr = el.previewScroll.scrollHeight - el.previewScroll.clientHeight;
    if (maxEd <= 0 || maxPr <= 0) return;

    const scrollTop = el.previewScroll.scrollTop;
    const anchors = getLineAnchors();
    const lh = getEditorLineHeight();
    if (anchors.length >= 2) {
      let targetLine = 1;
      if (scrollTop <= anchors[0].top) {
        targetLine = 1;
      } else if (scrollTop >= anchors[anchors.length - 1].top) {
        targetLine = state.lineCount;
      } else {
        for (let i = 0; i < anchors.length - 1; i++) {
          const a = anchors[i];
          const b = anchors[i + 1];
          if (scrollTop >= a.top && scrollTop <= b.top) {
            const ratio = (scrollTop - a.top) / Math.max(1, b.top - a.top);
            targetLine = a.line + ratio * (b.line - a.line);
            break;
          }
        }
      }
      ed.scrollTop = Math.max(0, Math.min(maxEd, (targetLine - 1) * lh));
    } else {
      ed.scrollTop = (scrollTop / maxPr) * maxEd;
    }
    el.editorGutter.scrollTop = ed.scrollTop;
  }

  function getLineAnchors() {
    const nodes = el.previewContent.querySelectorAll('[data-line]');
    const list = [];
    for (const n of nodes) {
      const line = Number(n.dataset.line);
      if (line > 0) {
        list.push({ line, top: n.offsetTop });
      }
    }
    return list;
  }

  // ==================== Lightbox ====================
  function applyLightboxTransform() {
    el.lightboxContent.style.transform = `translate(${state.lbX}px, ${state.lbY}px) scale(${state.lbScale})`;
    el.lightboxScale.textContent = `${Math.round(state.lbScale * 100)}%`;
  }

  function openImageLightbox(src, alt) {
    state.lbScale = 1; state.lbX = 0; state.lbY = 0;
    el.lightboxContent.innerHTML = `<img src="${escapeHtml(src)}" alt="${escapeHtml(alt || '')}" />`;
    el.lightbox.classList.remove('hidden');
    applyLightboxTransform();
  }

  function openSvgLightbox(svgHtml) {
    state.lbScale = 1; state.lbX = 0; state.lbY = 0;
    el.lightboxContent.innerHTML = `<div class="svg-wrap">${svgHtml}</div>`;
    el.lightbox.classList.remove('hidden');
    applyLightboxTransform();
  }

  function closeLightbox() {
    el.lightbox.classList.add('hidden');
    el.lightboxContent.innerHTML = '';
  }

  // Drag pan in lightbox
  let lbDragging = false;
  let lbStartX = 0, lbStartY = 0;
  el.lightboxStage.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    lbDragging = true;
    lbStartX = e.clientX - state.lbX;
    lbStartY = e.clientY - state.lbY;
  });
  window.addEventListener('mousemove', (e) => {
    if (!lbDragging) return;
    state.lbX = e.clientX - lbStartX;
    state.lbY = e.clientY - lbStartY;
    applyLightboxTransform();
  });
  window.addEventListener('mouseup', () => { lbDragging = false; });
  el.lightboxStage.addEventListener('wheel', (e) => {
    e.preventDefault();
    const factor = e.deltaY < 0 ? 1.15 : 0.87;
    state.lbScale = Math.max(0.4, Math.min(4.5, state.lbScale * factor));
    applyLightboxTransform();
  }, { passive: false });
  el.lightboxStage.addEventListener('click', (e) => {
    if (e.target === el.lightboxStage) closeLightbox();
  });
  el.lbZoomIn.addEventListener('click', () => {
    state.lbScale = Math.min(4.5, state.lbScale * 1.2);
    applyLightboxTransform();
  });
  el.lbZoomOut.addEventListener('click', () => {
    state.lbScale = Math.max(0.4, state.lbScale / 1.2);
    applyLightboxTransform();
  });
  el.lbZoomReset.addEventListener('click', () => {
    state.lbScale = 1; state.lbX = 0; state.lbY = 0;
    applyLightboxTransform();
  });
  el.lbClose.addEventListener('click', closeLightbox);

  // ==================== Splitter Drag ====================
  let splitting = false;
  el.splitter.addEventListener('mousedown', (e) => {
    e.preventDefault();
    splitting = true;
    el.splitter.classList.add('dragging');
  });
  window.addEventListener('mousemove', (e) => {
    if (!splitting) return;
    const rect = el.workspace.getBoundingClientRect();
    const tocW = state.tocVisible ? el.tocPane.offsetWidth : 0;
    const avail = rect.width - tocW - el.splitter.offsetWidth;
    if (avail <= 360) return;
    const leftW = Math.max(180, Math.min(avail - 180, e.clientX - rect.left - tocW));
    const ratio = (leftW / avail) * 100;
    el.editorPane.style.flex = `0 0 ${ratio}%`;
    el.previewPane.style.flex = `1 1 ${100 - ratio}%`;
  });
  window.addEventListener('mouseup', () => {
    if (splitting) {
      splitting = false;
      el.splitter.classList.remove('dragging');
    }
  });

  // ==================== Update Modal ====================
  function openUpdateModal(title, bodyHtml, showPrimary = false, primaryText = '立即更新', onPrimary = null) {
    el.updTitle.textContent = title;
    el.updBody.innerHTML = bodyHtml;
    el.updProgressWrap.classList.add('hidden');
    el.updProgressBar.style.width = '0%';
    el.updProgressText.textContent = '0%';
    el.updBtnPrimary.classList.toggle('hidden', !showPrimary);
    el.updBtnPrimary.disabled = false;
    el.updBtnPrimary.textContent = primaryText;
    el.updBtnPrimary.onclick = onPrimary;
    el.updModal.classList.remove('hidden');
  }

  function closeUpdateModal() {
    el.updModal.classList.add('hidden');
  }

  el.updClose.addEventListener('click', closeUpdateModal);
  el.updBtnSecondary.addEventListener('click', closeUpdateModal);

  function triggerManualUpdateCheck() {
    openUpdateModal('检查更新', `<p>正在连接 GitHub Releases 检测最新版本（当前 v${escapeHtml(state.version)}）...</p>`);
    post({ cmd: 'check_update', manual: true });
  }

  // ==================== Editor Helpers ====================
  function insertAtCursor(text) {
    const ed = el.editor;
    const start = ed.selectionStart;
    const end = ed.selectionEnd;
    ed.setRangeText(text, start, end, 'end');
    ed.focus();
    setDirty(true);
    updateGutter();
    updateCursorStatus();
    requestRender();
  }

  function wrapSelection(prefix, suffix) {
    const ed = el.editor;
    const start = ed.selectionStart;
    const end = ed.selectionEnd;
    const sel = ed.value.slice(start, end);
    const replacement = `${prefix}${sel}${suffix}`;
    ed.setRangeText(replacement, start, end, 'select');
    if (sel.length === 0) {
      ed.setSelectionRange(start + prefix.length, start + prefix.length);
    }
    ed.focus();
    setDirty(true);
    updateGutter();
    updateCursorStatus();
    requestRender();
  }

  el.editor.addEventListener('input', () => {
    setDirty(true);
    updateGutter();
    updateCursorStatus();
    requestRender();
  });

  el.editor.addEventListener('scroll', () => {
    el.editorGutter.scrollTop = el.editor.scrollTop;
    syncPreviewToEditor();
  });

  el.previewScroll.addEventListener('scroll', syncEditorToPreview);

  el.editor.addEventListener('click', updateCursorStatus);
  el.editor.addEventListener('keyup', updateCursorStatus);

  // Paste image support
  el.editor.addEventListener('paste', (e) => {
    const items = e.clipboardData?.items;
    if (!items) return;
    for (const item of items) {
      if (item.type && item.type.startsWith('image/')) {
        e.preventDefault();
        const blob = item.getAsFile();
        if (!blob) return;
        const ext = item.type.split('/')[1]?.replace('jpeg', 'jpg') || 'png';
        const reader = new FileReader();
        reader.onload = () => {
          const dataUrl = String(reader.result || '');
          const base64 = dataUrl.includes(',') ? dataUrl.split(',')[1] : dataUrl;
          post({ cmd: 'save_pasted_image', ext, base64 });
        };
        reader.readAsDataURL(blob);
        return;
      }
    }
  });

  // Smart Tab & Enter list continuation
  el.editor.addEventListener('keydown', (e) => {
    const ed = el.editor;
    if (e.key === 'Tab') {
      e.preventDefault();
      if (e.shiftKey) {
        const start = ed.selectionStart;
        const lineStart = ed.value.lastIndexOf('\n', start - 1) + 1;
        if (ed.value.slice(lineStart, lineStart + 2) === '  ') {
          ed.setRangeText('', lineStart, lineStart + 2, 'preserve');
          setDirty(true);
          requestRender();
        }
      } else {
        insertAtCursor('  ');
      }
      return;
    }
    if (e.key === 'Enter' && !e.shiftKey && !e.ctrlKey && !e.altKey) {
      const start = ed.selectionStart;
      const lineStart = ed.value.lastIndexOf('\n', start - 1) + 1;
      const curLine = ed.value.slice(lineStart, start);
      const taskMatch = curLine.match(/^(\s*[-*+]\s+\[[ xX]\]\s+)(.*)$/);
      const bulletMatch = curLine.match(/^(\s*[-*+]\s+)(.*)$/);
      const numMatch = curLine.match(/^(\s*)(\d+)(\.\s+)(.*)$/);
      if (taskMatch) {
        if (!taskMatch[2].trim()) {
          e.preventDefault();
          ed.setRangeText('\n', lineStart, start, 'end');
        } else {
          e.preventDefault();
          insertAtCursor('\n' + taskMatch[1].replace(/\[[xX]\]/, '[ ]'));
        }
        return;
      }
      if (bulletMatch) {
        if (!bulletMatch[2].trim()) {
          e.preventDefault();
          ed.setRangeText('\n', lineStart, start, 'end');
        } else {
          e.preventDefault();
          insertAtCursor('\n' + bulletMatch[1]);
        }
        return;
      }
      if (numMatch) {
        if (!numMatch[4].trim()) {
          e.preventDefault();
          ed.setRangeText('\n', lineStart, start, 'end');
        } else {
          e.preventDefault();
          insertAtCursor(`\n${numMatch[1]}${Number(numMatch[2]) + 1}${numMatch[3]}`);
        }
        return;
      }
    }
  });

  // Global shortcuts
  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!el.lightbox.classList.contains('hidden')) closeLightbox();
      else if (!el.updModal.classList.contains('hidden')) closeUpdateModal();
      else el.recentMenu.classList.add('hidden');
      return;
    }
    if (e.ctrlKey && !e.altKey) {
      const k = e.key.toLowerCase();
      if (k === 's' && e.shiftKey) {
        e.preventDefault();
        post({ cmd: 'save_as', content: el.editor.value });
      } else if (k === 's') {
        e.preventDefault();
        post({ cmd: 'save_file', content: el.editor.value });
      } else if (k === 'o') {
        e.preventDefault();
        post({ cmd: 'open_file', dirty: state.dirty });
      } else if (k === 'n') {
        e.preventDefault();
        post({ cmd: 'new_file', dirty: state.dirty });
      } else if (k === 'b' && document.activeElement === el.editor) {
        e.preventDefault();
        wrapSelection('**', '**');
      } else if (k === 'i' && document.activeElement === el.editor) {
        e.preventDefault();
        wrapSelection('*', '*');
      }
    }
  });

  // ==================== Toolbar Events ====================
  el.btnNew.addEventListener('click', () => post({ cmd: 'new_file', dirty: state.dirty }));
  el.btnOpen.addEventListener('click', () => post({ cmd: 'open_file', dirty: state.dirty }));
  el.btnSave.addEventListener('click', () => post({ cmd: 'save_file', content: el.editor.value }));
  el.btnSaveAs.addEventListener('click', () => post({ cmd: 'save_as', content: el.editor.value }));
  el.btnRecent.addEventListener('click', (e) => {
    e.stopPropagation();
    updateRecentMenu();
    el.recentMenu.classList.toggle('hidden');
  });
  document.addEventListener('click', (e) => {
    if (!el.recentMenu.contains(e.target) && e.target !== el.btnRecent) {
      el.recentMenu.classList.add('hidden');
    }
  });
  el.btnToc.addEventListener('click', () => applyTocVisible(!state.tocVisible, true));
  document.querySelectorAll('[data-view]').forEach((btn) => {
    btn.addEventListener('click', () => applyViewMode(btn.dataset.view, true));
  });
  document.querySelectorAll('[data-theme]').forEach((btn) => {
    btn.addEventListener('click', () => applyTheme(btn.dataset.theme, true));
  });
  el.btnUpdate.addEventListener('click', () => {
    if (state.latestUpdate && state.latestUpdate.has_update) {
      showUpdateAvailableModal(state.latestUpdate);
    } else {
      triggerManualUpdateCheck();
    }
  });

  function showUpdateAvailableModal(info) {
    const notes = info.release_notes ? `<div class="upd-notes">${escapeHtml(info.release_notes)}</div>` : '';
    const html = `
      <p>发现新版本 <strong>v${escapeHtml(info.latest_version)}</strong>（当前 v${escapeHtml(info.current_version)}）。</p>
      ${notes}
    `;
    if (info.download_url) {
      openUpdateModal('发现新版本', html, true, '立即更新', () => {
        el.updBtnPrimary.disabled = true;
        el.updBtnPrimary.textContent = '正在下载...';
        el.updProgressWrap.classList.remove('hidden');
        post({
          cmd: 'install_update',
          download_url: info.download_url,
          latest_version: info.latest_version,
        });
      });
    } else {
      openUpdateModal('发现新版本', html, true, '前往下载页', () => {
        post({ cmd: 'open_external', url: info.release_url });
      });
    }
  }

  // ==================== Bridge from Rust ====================
  window.__marklite = {
    emit(eventName, payload) {
      switch (eventName) {
        case 'init':
          state.version = payload.version || '0.1.0';
          el.updateLabel.textContent = `检查更新 v${state.version}`;
          state.filePath = payload.file_path || null;
          state.fileName = payload.file_name || '欢迎使用 MarkLite.md';
          state.recentFiles = payload.recent_files || [];
          state.dirty = false;
          state.smokeTest = !!payload.smoke_test;
          el.editor.value = payload.content || '';
          applyTheme(payload.theme || 'github', false);
          applyViewMode(payload.view_mode || 'split', false);
          applyTocVisible(payload.toc_visible !== false, false);
          updateDocHeader();
          updateGutter();
          updateCursorStatus();
          requestRender(true);
          break;

        case 'file_loaded':
          state.filePath = payload.path || null;
          state.fileName = payload.name || '未命名.md';
          state.recentFiles = payload.recent_files || state.recentFiles;
          state.dirty = false;
          state.mermaidLastGood.clear();
          el.editor.value = payload.content || '';
          el.editor.scrollTop = 0;
          el.previewScroll.scrollTop = 0;
          updateDocHeader();
          updateGutter();
          updateCursorStatus();
          requestRender(true);
          break;

        case 'file_saved':
          state.filePath = payload.path || state.filePath;
          state.fileName = payload.name || state.fileName;
          state.recentFiles = payload.recent_files || state.recentFiles;
          state.dirty = false;
          updateDocHeader();
          showToast(`已保存：${state.fileName}`);
          break;

        case 'rendered':
          if (payload.id < state.renderSeq) return; // Discard stale render
          state.hasMermaid = !!payload.has_mermaid;
          state.wordCount = payload.word_count || 0;
          state.lineCount = payload.line_count || 1;
          el.previewContent.innerHTML = payload.html || '';
          el.stStats.textContent = `${state.lineCount} 行 · ${state.wordCount} 字`;
          enhanceRenderedDom();
          renderToc(payload.toc || []);
          if (state.hasMermaid) {
            scheduleMermaidRender(state.mermaidReady ? 120 : 20);
          }
          if (state.smokeTest) {
            state.smokeTest = false;
            post({
              cmd: 'smoke_rendered',
              toc_count: (payload.toc || []).length,
              html_len: (payload.html || '').length,
            });
          }
          break;

        case 'insert_text':
          insertAtCursor(payload.text || '');
          break;

        case 'toast':
          showToast(payload.message || '', payload.kind || 'info');
          break;

        case 'update_status':
          if (!payload.ok) {
            if (payload.manual) {
              openUpdateModal(
                '检查更新失败',
                `<p>暂时无法连接 GitHub Releases：</p><div class="upd-notes">${escapeHtml(payload.error || '未知错误')}</div>`
              );
            }
            return;
          }
          state.latestUpdate = payload.info;
          if (payload.info.has_update) {
            el.updateDot.classList.remove('hidden');
            el.updateLabel.textContent = `发现新版 v${payload.info.latest_version}`;
            if (payload.manual) showUpdateAvailableModal(payload.info);
          } else {
            el.updateDot.classList.add('hidden');
            el.updateLabel.textContent = `检查更新 v${state.version}`;
            if (payload.manual) {
              openUpdateModal(
                '已是最新版本',
                `<p>当前 <strong>MarkLite v${escapeHtml(payload.info.current_version)}</strong> 已是最新版本，无需更新。</p>`,
                true,
                '打开 Releases',
                () => post({ cmd: 'open_external', url: payload.info.release_url })
              );
            }
          }
          break;

        case 'update_progress': {
          const pct = Math.max(0, Math.min(100, Number(payload.percent) || 0));
          el.updProgressWrap.classList.remove('hidden');
          el.updProgressBar.style.width = `${pct}%`;
          el.updProgressText.textContent = `${pct}%`;
          break;
        }

        case 'update_done':
          if (payload.ok) {
            el.updProgressBar.style.width = '100%';
            el.updProgressText.textContent = '100%';
            el.updTitle.textContent = '更新完成';
            el.updBody.innerHTML = '<p>新版本已下载并完成校验与原地替换，点击下方按钮立即重启生效。</p>';
            el.updBtnPrimary.classList.remove('hidden');
            el.updBtnPrimary.disabled = false;
            el.updBtnPrimary.textContent = '立即重启';
            el.updBtnPrimary.onclick = () => post({ cmd: 'restart_app' });
          } else {
            el.updTitle.textContent = '更新失败';
            el.updBody.innerHTML = `<p>自动更新未能完成：</p><div class="upd-notes">${escapeHtml(payload.error || '未知错误')}</div>`;
            el.updBtnPrimary.disabled = false;
            el.updBtnPrimary.textContent = '前往下载页';
            el.updBtnPrimary.onclick = () => {
              if (state.latestUpdate?.release_url) {
                post({ cmd: 'open_external', url: state.latestUpdate.release_url });
              }
            };
          }
          break;
      }
    },
  };

  // Notify Rust backend that WebView UI is ready
  post({ cmd: 'ready' });
})();
