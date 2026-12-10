// Once activated, this worker never returns to its event loop. Only the browser ending its process can stop it.
fetch('/report?other=boot');
self.onactivate = () => {
    fetch('/report?other=busy').then(() => {
        for (;;) {}
    });
};
