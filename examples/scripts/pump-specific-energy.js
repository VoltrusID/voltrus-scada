// Specific energy (kW per m3/h) of every Pump instance, written to its `kpi` tag
// whenever its power or flow changes, at most every 5 s per pump.
// Runs as a service (it calls tags.subscribe). Needs the shared module "utils":
//   exports.ratio = function (a, b) { return a != null && b ? a / b : null; };
// docs/scripting.md#example-a-kpi-for-every-instance-of-a-type
var u = use('utils');
var pumps = tags.instances('pump');

pumps.forEach(function (p) {
  if (!p.tags.power || !p.tags.flow || !p.tags.kpi) return;
  function update() {
    var kpi = u.ratio(tags.value(p.tags.power), tags.value(p.tags.flow));
    if (kpi !== null) tags.write(p.tags.kpi, Math.round(kpi * 1000) / 1000, { reason: 'specific energy' });
  }
  tags.subscribe([p.tags.power, p.tags.flow], update, { min_interval_ms: 5000 });
});
log('specific energy for', pumps.length, 'pumps');
