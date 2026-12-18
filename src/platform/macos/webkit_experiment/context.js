// SPDX-License-Identifier: GPL-3.0-only

((x, y) => {
    const target = document.elementFromPoint(x, y);
    const parent = (selector) => target instanceof Element ? target.closest(selector) : null;
    const link = parent("a[href],area[href]");
    const image = parent("img");
    const input = parent("input,textarea");
    const editing = document.activeElement === input && input !== null;
    const password = input instanceof HTMLInputElement && input.type === "password";
    const contenteditable = target instanceof HTMLElement && target.isContentEditable;
    const editable = contenteditable || (editing && !input.readOnly && !input.disabled);
    let selection = password ? "" : String(window.getSelection() ?? "");
    if (!password && editing && typeof input.selectionStart === "number") {
        selection = input.value.slice(input.selectionStart, input.selectionEnd);
    }
    return JSON.stringify({
        link: link?.href?.slice(0, 8192) ?? null,
        image: (image?.currentSrc || image?.src)?.slice(0, 8192) ?? null,
        selection: selection.slice(0, 8192),
        editable,
    });
})(__POINT__)
