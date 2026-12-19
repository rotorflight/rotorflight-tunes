// Extras for the pages; everything else works without this script.

for (const time of document.querySelectorAll('time[data-ts]')) {
    time.textContent = new Date(time.dataset.ts * 1000).toLocaleDateString(undefined, { dateStyle: 'medium' });
}

/** Shows a message on a button for a moment. */
function flash(button, message) {
    const label = button.querySelector('span');
    label.dataset.label ??= label.textContent;
    label.textContent = message;
    setTimeout(() => (label.textContent = label.dataset.label), 2000);
}

for (const button of document.querySelectorAll('[data-copy], [data-copy-from]')) {
    button.hidden = !navigator.clipboard;
    button.addEventListener('click', async () => {
        try {
            const { copy, copyFrom } = button.dataset;
            await navigator.clipboard.writeText(copy ?? document.getElementById(copyFrom).textContent);
            flash(button, 'Copied');
        } catch {
            flash(button, "Couldn't copy");
        }
    });
}

for (const label of document.querySelectorAll('[data-select-all]')) {
    const all = label.querySelector('input');
    const boxes = [...document.querySelectorAll('.admin-list input[type="checkbox"]')];
    const update = () => {
        const checked = boxes.filter((box) => box.checked).length;
        all.checked = checked === boxes.length;
        all.indeterminate = checked > 0 && checked < boxes.length;
    };
    label.hidden = false;
    all.addEventListener('change', () => boxes.forEach((box) => (box.checked = all.checked)));
    boxes.forEach((box) => box.addEventListener('change', update));
    // The browser may have kept the selection when going back.
    update();
}

async function dataUrl(url) {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`${url}: ${response.status}`);
    const blob = await response.blob();
    return new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result);
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(blob);
    });
}

/**
 * The sheet as a PNG: the browser draws the same HTML and CSS again, inside an
 * SVG image. Such an image can't load anything, so its fonts and logo are
 * put in as data URLs.
 */
async function sheetImage() {
    const WIDTH = 1200;
    const SCALE = 2;

    // As wide as on a desktop, whatever this screen is.
    const frame = document.createElement('div');
    frame.className = 'sheet-frame sheet-export';
    frame.append(document.querySelector('.sheet').cloneNode(true));
    for (const img of frame.querySelectorAll('img')) {
        img.src = await dataUrl(img.src);
        await img.decode();
    }
    document.body.append(frame);
    const height = Math.ceil(frame.getBoundingClientRect().height);
    frame.remove();

    const stylesheet = document.querySelector('link[rel="stylesheet"]').href;
    let css = await (await fetch(stylesheet)).text();
    for (const [url, path] of [...css.matchAll(/url\('(\/assets\/[^']+)'\)/g)]) {
        css = css.replace(url, `url('${await dataUrl(path)}')`);
    }
    const style = document.createElement('style');
    style.textContent = css;
    frame.prepend(style);

    const html = new XMLSerializer().serializeToString(frame);
    const svg =
        `<svg xmlns="http://www.w3.org/2000/svg" width="${WIDTH}" height="${height}">` +
        `<foreignObject width="100%" height="100%">${html}</foreignObject></svg>`;
    const image = new Image();
    image.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
    await image.decode();

    const canvas = document.createElement('canvas');
    canvas.width = WIDTH * SCALE;
    canvas.height = height * SCALE;
    const context = canvas.getContext('2d');
    context.scale(SCALE, SCALE);
    context.drawImage(image, 0, 0, WIDTH, height);
    return new Promise((resolve, reject) =>
        canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error('no image'))), 'image/png'),
    );
}

for (const button of document.querySelectorAll('[data-save-image]')) {
    button.hidden = false;
    button.addEventListener('click', async () => {
        button.disabled = true;
        try {
            const link = document.createElement('a');
            link.href = URL.createObjectURL(await sheetImage());
            const name = document.querySelector('.sheet h1').textContent;
            link.download = `${name.replace(/[^\p{L}\p{N}.-]+/gu, '_')}_tune.png`;
            link.click();
            setTimeout(() => URL.revokeObjectURL(link.href), 10000);
        } catch (error) {
            console.error(error);
            flash(button, 'Not possible here');
        } finally {
            button.disabled = false;
        }
    });
}
