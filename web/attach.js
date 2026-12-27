// Runs inside the ChatGPT page of the help panel. Puts the question and the screenshot in the
// message box and stops there: the user reads it over and presses send.
(async (text, picture) => {
  if (window.__vanta) return;
  window.__vanta = true;
  const wait = ms => new Promise(r => setTimeout(r, ms));
  const tell = m => window.ipc.postMessage(m);
  const box = () => document.querySelector('#prompt-textarea') || document.querySelector('form [contenteditable="true"], form textarea');
  for (let i = 0; i < 80 && !box(); i++) await wait(250);
  if (!box()) { window.__vanta = false; return tell('attach failed'); }
  await wait(700);
  const form = () => box()?.closest('form') || document;
  const pictures = () => form().querySelectorAll('img, [style*="blob:"], [style*="background-image"], button[aria-label*="Remove" i]').length;
  const put = data => { const b = box(); b.focus(); b.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true })); };
  if (text && !(box().value || box().textContent).trim()) {
    box().focus();
    document.execCommand('insertText', false, text);
  }
  if (!picture) return tell('attach done');
  const bytes = Uint8Array.from(atob(picture), c => c.charCodeAt(0));
  const before = pictures();
  const data = new DataTransfer();
  data.items.add(new File([bytes], 'game.jpg', { type: 'image/jpeg' }));
  put(data);
  for (let i = 0; i < 24; i++) { await wait(250); if (pictures() > before) return tell('attach done'); }
  window.__vanta = false;
  tell('attach failed');
})
