// Zedora website — lightweight enhancements.
document.querySelectorAll('pre.code code').forEach(el => {
  const btn = document.createElement('button');
  btn.textContent = 'copy';
  btn.style.cssText = 'position:absolute;top:.4rem;right:.4rem;background:#30363d;color:#e6edf3;border:0;border-radius:4px;padding:.15rem .5rem;cursor:pointer;font-size:.75rem';
  btn.onclick = () => navigator.clipboard.writeText(el.innerText);
  el.parentElement.style.position = 'relative';
  el.parentElement.appendChild(btn);
});
