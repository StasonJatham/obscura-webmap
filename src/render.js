(() => {
    const compact = (value, limit = 160) => String(value || '').replace(/\s+/g, ' ').trim().slice(0, limit);
    const absolute = (reference, base) => {
        if (!reference || reference.length > 4096) return '';
        try { return new URL(reference, base).href; } catch (_) { return ''; }
    };
    const roots = [document];
    const links = [];
    const assets = [];
    const forms = [];
    const inputs = [];
    const headings = [];
    const seen = new Set();
    const formIndices = new Map();
    const limit = 4000;
    let truncated = false;
    const add = (list, value) => {
        if (list.length < limit) list.push(value);
        else truncated = true;
    };
    const reference = (list, url, kind, label = '') => {
        if (!url || seen.has(kind + ' ' + url)) return;
        if (seen.size >= limit * 2) {
            truncated = true;
            return;
        }
        seen.add(kind + ' ' + url);
        add(list, {url, kind, label});
    };
    for (let index = 0; index < roots.length; index++) {
        const root = roots[index];
        const base = document.baseURI || location.href;
        for (const element of root.querySelectorAll('form')) {
            if (forms.length === limit) { truncated = true; break; }
            formIndices.set(element, forms.length);
            add(forms, {
                action: absolute(element.getAttribute('action') || location.href, base),
                method: String(element.getAttribute('method') || 'GET').toUpperCase(),
                name: compact(element.getAttribute('aria-label') || element.getAttribute('name'))
            });
        }
        for (const element of root.querySelectorAll('*')) {
            if (element.shadowRoot && roots.length < 128) roots.push(element.shadowRoot);
            else if (element.shadowRoot) truncated = true;
            const tag = element.localName;
            const attr = name => element.getAttribute(name);
            const text = () => compact(element.innerText || element.textContent);
            if ((tag === 'a' || tag === 'area') && attr('href')) {
                const url = absolute(attr('href'), base);
                if (attr('download') !== null) reference(assets, url, 'download', text());
                else reference(links, url, 'link', text());
            }
            if (tag === 'iframe') reference(links, absolute(attr('src'), base), 'frame');
            if (tag === 'link') {
                const rel = (attr('rel') || '').toLowerCase();
                const url = absolute(attr('href'), base);
                if (['canonical', 'next', 'prev', 'alternate', 'service-desc'].includes(rel)) {
                    reference(links, url, rel);
                } else if (['stylesheet', 'icon', 'preload', 'modulepreload', 'manifest', 'apple-touch-icon'].includes(rel)) {
                    reference(assets, url, rel);
                }
            }
            if (['script', 'img', 'source', 'audio', 'video', 'track', 'embed', 'object'].includes(tag)) {
                for (const name of ['src', 'data-src', 'poster', ...(tag === 'object' ? ['data'] : [])]) {
                    reference(assets, absolute(attr(name), base), tag);
                }
                const srcset = attr('srcset') || attr('data-srcset') || '';
                if (!srcset.includes('data:')) {
                    for (const item of srcset.split(',')) {
                        reference(assets, absolute(item.trim().split(/\s+/)[0], base), tag);
                    }
                }
            }
            if (/^h[1-6]$/.test(tag) && headings.length < 100) {
                headings.push({level: Number(tag[1]), text: text()});
            }
            const role = attr('role');
            if (['input', 'textarea', 'select', 'button'].includes(tag) ||
                ['textbox', 'combobox', 'checkbox', 'switch', 'button'].includes(role) ||
                ['true', '', 'plaintext-only'].includes(attr('contenteditable'))) {
                const labelledBy = (attr('aria-labelledby') || '').split(/\s+/)
                    .map(id => (root.getElementById?.(id) || document.getElementById(id))?.textContent || '').join(' ');
                const labels = Array.from(element.labels || []).map(label => label.textContent).join(' ');
                add(inputs, {
                    tag, type: compact(attr('type') || role || (tag === 'input' ? 'text' : tag)),
                    name: compact(attr('name')), id: compact(attr('id')),
                    label: compact(attr('aria-label') || labelledBy.trim() || labels || (tag === 'button' ? text() : '')),
                    placeholder: compact(attr('placeholder')),
                    required: attr('required') !== null || attr('aria-required') === 'true',
                    form: formIndices.get(element.form || element.closest('form')) ?? null
                });
            }
        }
    }
    const body = document.body;
    const content = document.querySelector('main, [role=main], article') || body;
    const isJson = (document.contentType || '').toLowerCase().includes('json');
    const raw = isJson || body?.firstElementChild?.localName === 'pre'
        ? (body?.textContent || '').slice(0, 1000000)
        : '';
    return {
        url: location.href,
        title: compact(document.title, 300),
        description: compact(document.querySelector('meta[name=description]')?.getAttribute('content'), 300),
        text: isJson ? '' : compact(content?.innerText || content?.textContent, 2500),
        headings, links, assets, forms, inputs, raw, truncated
    };
})()
