// Refreshes the live part of the overview every few seconds, and asks before destructive actions.
(function () {
    const REFRESH_MS = 3000;

    document.addEventListener('submit', (event) => {
        const message = event.target.dataset.confirm;
        if (message && !window.confirm(message)) {
            event.preventDefault();
        }
    });

    const live = document.getElementById('live');
    if (!live) {
        return;
    }

    let busy = false;

    async function refresh() {
        if (busy || document.hidden) {
            return;
        }
        busy = true;
        try {
            const response = await fetch(live.dataset.live, {
                headers: { Accept: 'text/html' },
                credentials: 'same-origin',
            });
            if (response.ok) {
                live.innerHTML = await response.text();
            }
        } catch (error) {
            // Keep the last good numbers on screen and try again on the next tick.
        } finally {
            busy = false;
        }
    }

    setInterval(refresh, REFRESH_MS);
    document.addEventListener('visibilitychange', refresh);
})();
