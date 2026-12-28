const root = document.documentElement;
const englishTitle = document.title;
const description = document.querySelector('meta[name="description"]');
const englishDescription = description.content;
const language = document.querySelector('#language');

function showLanguage(lang) {
  root.lang = lang;
  document.title = lang === 'zh' ? 'Otter — 适用于 macOS、Windows 和 Linux 的本地笔记应用' : englishTitle;
  description.content = lang === 'zh'
    ? 'Otter 是一款免费开源的本地笔记应用，支持离线写作、富文本、画板、Markdown 导入和 Git 同步。'
    : englishDescription;
}

let preference;
try { preference = localStorage.getItem('otter-language'); } catch {}
showLanguage(preference || (navigator.language.startsWith('zh') ? 'zh' : 'en'));
language.addEventListener('click', () => {
  showLanguage(root.lang === 'en' ? 'zh' : 'en');
  try { localStorage.setItem('otter-language', root.lang); } catch {}
});

const notes = document.querySelectorAll('.preview button');
for (const button of notes) {
  button.addEventListener('click', () => {
    for (const item of notes) {
      item.setAttribute('aria-pressed', item === button);
      document.getElementById(item.getAttribute('aria-controls')).hidden = item !== button;
    }
    const title = document.getElementById(button.getAttribute('aria-controls')).querySelector('h2');
    document.querySelector('#current').replaceChildren(...Array.from(title.children, span => span.cloneNode(true)));
  });
}

// Keep the static release links until GitHub has published the entire next set.
async function updateDownloads() {
  const response = await fetch('https://api.github.com/repos/iuxt/otter/releases/latest', {
    signal: AbortSignal.timeout(6000)
  });
  if (!response.ok) return;
  const {tag_name: tag, assets} = await response.json();
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) return;
  const packages = Array.from(document.querySelectorAll('.package'));
  const urls = packages.map(link =>
    'https://github.com/iuxt/otter/releases/download/' + tag + '/otter-' + tag.slice(1) + '-' + link.dataset.suffix
  );
  if (!urls.every(url => assets.some(asset => asset.browser_download_url === url))) return;
  packages.forEach((link, i) => link.href = urls[i]);
  document.querySelectorAll('.version').forEach(label => label.textContent = tag);
}
updateDownloads().catch(() => {}); // Offline or rate limited. The bundled links still work.
