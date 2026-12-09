import { describe } from './lib/describe.js';
import { target } from './target.js';

// The tests watch the worker through requests it makes: the browser process sees each one, with the origin it holds
// for this worker, so what the worker says about itself is only ever compared with that.
const report = (key, value) => fetch(`/report?${key}=${encodeURIComponent(value)}`);

report('boot', describe(self));
self.oninstall = () => report('event', 'install');
self.onactivate = () => report('event', 'activate');

// Another extension's package is not this one's to read.
if (target) {
    fetch(`chrome-extension://${target}/private/secret.txt`).then(
        (response) => report('peek', response.ok ? 'read' : 'blocked'),
        () => report('peek', 'blocked'),
    );
}
