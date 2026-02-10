// Live mode: poll companion JS file for data updates.
// Injected into plots.html when live_js_filename is set.
var currentVersion = 0;
var currentDag = '';
function pollData() {
  var s = document.createElement('script');
  s.src = '{{JS_FILENAME}}?t=' + Date.now();
  s.onload = function() {
    if (window.RVC_VERSION && window.RVC_VERSION !== currentVersion) {
      currentVersion = window.RVC_VERSION;
      renderAll(window.RVC_SECTIONS);
      // Update status badge if signalled
      var badge = document.getElementById('live-badge');
      if (badge && window.RVC_STATUS) {
        if (window.RVC_STATUS === 'done') {
          badge.className = 'bg-green-600 text-white text-xs font-semibold px-2 py-0.5 rounded-full';
          badge.textContent = '✓ DONE';
        } else if (window.RVC_STATUS === 'failed') {
          badge.className = 'bg-red-600 text-white text-xs font-semibold px-2 py-0.5 rounded-full';
          badge.textContent = '✗ FAILED';
        }
      }
    }

    if (window.RVC_MERMAID_DAG && window.RVC_MERMAID_DAG !== currentDag) {
      currentDag = window.RVC_MERMAID_DAG;
      if (typeof renderDag === 'function') {
        renderDag(currentDag);
      }
    }

    s.remove();
  };
  s.onerror = function() { s.remove(); };
  document.head.appendChild(s);
}
setInterval(pollData, 1000);
