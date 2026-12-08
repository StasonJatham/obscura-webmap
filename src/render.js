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
    const outputs = [];
    const headings = [];
    const seen = new Set();
    const formIndices = new Map();
    const formSelector = 'form,[role~="form"]';
    const formMethod = value => {
        const method = String(value || '').toUpperCase();
        return method === 'POST' || method === 'DIALOG' ? method : 'GET';
    };
    const formEnctype = value => {
        const enctype = String(value || '').toLowerCase();
        return ['multipart/form-data', 'text/plain'].includes(enctype)
            ? enctype : 'application/x-www-form-urlencoded';
    };
    const inputRoles = new Set([
        'textbox', 'searchbox', 'combobox', 'checkbox', 'switch', 'button', 'radio',
        'slider', 'spinbutton', 'listbox', 'option', 'menuitemcheckbox', 'menuitemradio', 'scrollbar'
    ]);
    const outputRoles = new Set(['alert', 'log', 'progressbar', 'status', 'timer']);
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
        for (const element of root.querySelectorAll(formSelector)) {
            if (forms.length === limit) { truncated = true; break; }
            formIndices.set(element, forms.length);
            const native = element.localName === 'form';
            add(forms, {
                action: native ? absolute(element.getAttribute('action') || location.href, base) : '',
                method: native ? formMethod(element.getAttribute('method')) : '',
                name: compact(element.getAttribute('aria-label') || element.getAttribute('name')),
                id: compact(element.getAttribute('id')),
                enctype: native ? formEnctype(element.getAttribute('enctype')) : ''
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
            const roles = attr('role')?.trim().toLowerCase().split(/\s+/);
            const role = roles?.find(role => inputRoles.has(role));
            const editable = ['', 'true', 'plaintext-only'].includes(attr('contenteditable')?.toLowerCase()) ||
                (element === document.body && document.designMode?.toLowerCase() === 'on');
            if (['input', 'textarea', 'select', 'button'].includes(tag) || role || editable) {
                const labelledBy = (attr('aria-labelledby') || '').split(/\s+/)
                    .map(id => (root.getElementById?.(id) || document.getElementById(id))?.textContent || '').join(' ');
                const labels = Array.from(element.labels || []).map(label => label.textContent).join(' ');
                const owner = element.form || (attr('form') !== null
                    ? root.getElementById?.(attr('form')) : element.closest(formSelector));
                const type = compact(attr('type') || role || (tag === 'input' ? 'text' : tag === 'button' ? 'submit' : editable ? 'contenteditable' : tag));
                const submit = (tag === 'input' && ['submit', 'image'].includes(type.toLowerCase())) ||
                    (tag === 'button' && !['button', 'reset'].includes(type.toLowerCase()));
                add(inputs, {
                    tag, type,
                    name: compact(attr('name')), id: compact(attr('id')),
                    label: compact(attr('aria-label') || labelledBy.trim() || labels || (tag === 'button' ? text() : '')),
                    placeholder: compact(attr('placeholder')),
                    required: attr('required') !== null || attr('aria-required') === 'true',
                    disabled: element.matches(':disabled') || attr('aria-disabled') === 'true',
                    read_only: attr('readonly') !== null || attr('aria-readonly') === 'true',
                    multiple: attr('multiple') !== null || attr('aria-multiselectable') === 'true',
                    editable,
                    form: formIndices.get(owner) ?? null,
                    action_override: submit && attr('formaction') !== null ? absolute(attr('formaction') || location.href, base) : null,
                    method_override: submit && attr('formmethod') !== null ? formMethod(attr('formmethod')) : null
                });
            }
            const outputRole = roles?.find(role => outputRoles.has(role));
            const live = attr('aria-live')?.toLowerCase();
            if (tag === 'output' || outputRole || live === 'polite' || live === 'assertive') {
                add(outputs, {
                    tag, role: outputRole || '', live: live || '', id: compact(attr('id')),
                    name: compact(attr('name')), label: compact(attr('aria-label'))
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
        headings, links, assets, forms, inputs, outputs, raw, truncated
    };
})()
