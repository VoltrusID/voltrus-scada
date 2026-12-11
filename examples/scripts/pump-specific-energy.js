// Specific energy (kW per m3/h) of every Pump instance, written to an internal
// tag `<prefix>_specific_energy` (e.g. p101a_specific_energy) whenever the
// pump's power or flow changes, at most every 5 s per pump.
// Runs as a service (it calls tags.subscribe). Needs the shared module "utils":
//   exports.ratio = function (a, b) { return a != null && b ? a / b : null; };
// and one internal tag per pump, writable (docs/scripting.md#internal-tags).
var u = use('utils');
var pumps = tags.instances('pump');

pumps.forEach(function (p) {
  var kpi = p.prefix + '_specific_energy';
  if (!p.tags.power || !p.tags.flow || tags.get(kpi) === null) return; // no such tag
  function update() {
    var value = u.ratio(tags.value(p.tags.power), tags.value(p.tags.flow));
    if (value !== null) tags.write(kpi, Math.round(value * 1000) / 1000, { reason: 'specific energy' });
  }
  tags.subscribe([p.tags.power, p.tags.flow], update, { min_interval_ms: 5000 });
});
log('specific energy for', pumps.length, 'pumps');
