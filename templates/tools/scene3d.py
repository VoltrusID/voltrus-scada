"""Building blocks for the 3D screens of the industry templates.

A 3D screen is a screen whose settings row says `view: "3d"`; its other rows
are 3D things in metres (docs/screen-format.md#3d-screens):

  model3d  equipment: x, y = centre on the floor (x east, y = z south),
           width, height = footprint; config.model, h, elev, rot, bindings, actions
  pipe3d   config.points = [[x, y, z], ...] (y up), size, color, bindings.flow
  area3d   floor pad + camera preset; config.title, camera, screen (its 2D screen)
  kpi3d    a key figure over the scene; config.label, unit, format, bindings.value

The generators import this module (it sits next to them).
"""
import json
import re


def expr(e):
    return {'kind': 'expr', 'expr': e}


def mp(e, cases, other):
    return {'kind': 'map', 'expr': e, 'cases': cases, 'else': other}


def bind(r):
    return {'kind': 'tag', 'tag': r}


def v(r):
    return '{' + r + '}'


def state_of(run=None, trip=None, running_expr=None):
    """A state binding: fault while `trip`, running while `run` (or the expression), else stopped."""
    on = running_expr or (f'{v(run)} > 0' if run else 'false')
    if trip:
        return expr(f'{v(trip)} > 0 ? "fault" : ({on} ? "running" : "stopped")')
    return expr(f'{on} ? "running" : "stopped"')


def names_of(r, names, idle=''):
    """Step or state number → its name (index 0 is `idle`)."""
    return mp(v(r), [{'op': '==', 'v': i, 'out': n} for i, n in enumerate(names) if i > 0], idle)


# Product colours (muted, ISA-101: colour sparingly)
OIL = '#c9ab5a'
CRUDE = '#a8874a'
STEARIN = '#d8cfb4'
WATER = '#7d9bbf'
CHILLED = '#5f8fc4'
STEAM = '#b7bcc2'
MILK = '#efe9da'
CAUSTIC = '#b98fc9'
ACID = '#d39a5b'
NH3 = '#8fb3a5'
EARTH = '#b7a78a'
VAPOUR = '#a6b0ba'


MINOR_RANGE = 26


class Scene3D:
    """Rows of one 3D screen."""

    def __init__(self, sid, name, title, *, devices, camera=None, overview=None, label_range=None):
        self.id, self.name = sid, name
        self.rows, self.refs = [], []
        self.ref_re = re.compile(r'(?:' + '|'.join(devices) + r')/[a-z0-9_]+')
        cfg = {'kind': 'replace', 'view': '3d', 'title': title}
        if camera:
            cfg['camera'] = camera
        if overview:
            cfg['screen'] = overview
        if label_range:
            cfg['labelRange'] = label_range
        self._row('__screen', 'screen', 0, 0, 1920, 1080, cfg)

    def _row(self, rid, ty, x, y, w, h, cfg, sensors=None):
        cfg = {k: val for k, val in cfg.items() if val is not None}
        cfg['z'] = len(self.rows)
        row = {'equipment_id': rid, 'equipment_type': ty, 'x': round(x, 2), 'y': round(y, 2),
               'width': round(w, 2), 'height': round(h, 2), 'config': cfg}
        if sensors:
            row['sensors'] = sensors
            self.refs.extend(sensors)
        self.refs.extend(self.ref_re.findall(json.dumps(cfg)))
        self.rows.append(row)
        return row

    def area(self, aid, title, x, z, w, d, *, screen=None, subtitle=None, camera=None):
        return self._row(aid, 'area3d', x, z, w, d, {'title': title, 'subtitle': subtitle, 'screen': screen,
                                                      'camera': camera})

    def model(self, mid, kind, x, z, w, d, h=None, *, label=None, sensors=None, bindings=None, actions=None,
              elev=None, rot=None, minor=False, **params):
        """`minor`: small equipment whose label shows only from close by (MINOR_RANGE m)."""
        cfg = {'model': kind, 'h': h, 'elev': elev, 'rot': rot, 'label': label,
               'labelRange': MINOR_RANGE if minor else None, **params}
        if bindings:
            cfg['bindings'] = bindings
        if actions:
            cfg['actions'] = actions
        return self._row(mid, 'model3d', x, z, w, d, cfg, sensors)

    def pipe(self, pid, points, *, color=None, size=0.15, flow=None, color_binding=None):
        xs = [p[0] for p in points]
        zs = [p[2] for p in points]
        cfg = {'points': [[round(c, 2) for c in p] for p in points], 'size': size, 'color': color}
        b = {}
        if flow is True:
            cfg['flow'] = True
        elif flow is not None:
            b['flow'] = flow
        if color_binding is not None:
            b['color'] = color_binding
        if b:
            cfg['bindings'] = b
        return self._row(pid, 'pipe3d', (min(xs) + max(xs)) / 2, (min(zs) + max(zs)) / 2,
                         max(xs) - min(xs) + size, max(zs) - min(zs) + size, cfg)

    def kpi(self, kid, label, r, unit, fmt):
        return self._row(kid, 'kpi3d', 0, 0, 1, 1, {'label': label, 'unit': unit, 'format': fmt,
                                                    'bindings': {'value': bind(r)}})

    def doc(self, order):
        refs = []
        for r in self.refs:
            if r not in refs:
                refs.append(r)
        d = {'id': self.id, 'name': self.name, 'sort_order': order}
        if refs:
            d['tags'] = [{'ref': r, 'sort_order': i} for i, r in enumerate(refs)]
        d['scada'] = {'equipment': self.rows}
        return d


def popup(screen):
    return [{'do': 'open', 'screen': screen, 'as': 'popup'}]


def link_2d(screen_doc, scene_id, area):
    """Give a 2D screen's settings row its place in the 3D screen (toolbar 3D button)."""
    for row in screen_doc['scada']['equipment']:
        if row['equipment_id'] == '__screen':
            row['config']['scene3d'] = {'screen': scene_id, 'area': area}
            return
    raise ValueError(f"{screen_doc['id']} has no settings row")


def button_3d(scene_id, area):
    """Actions of the header's '3D view' button."""
    return [{'do': 'open', 'screen': scene_id, 'as': 'replace', 'area': area}]
