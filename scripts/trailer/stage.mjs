// Serialized into a blank page after leaving the authenticated dashboard.
// Every pixel on this page is a function of a validated plate and the frame number.
export function installStage(size, icon, owner) {
  const get = id => document.getElementById(id);
  const camera = get('camera'), viewport = get('viewport'), focus = get('focus'), detail = get('detail');
  const width = viewport.clientWidth, height = viewport.clientHeight;
  camera.style.width = size.width + 'px';
  camera.style.height = size.height + 'px';
  const assets = new Map();
  const imgURL = 'data:image/svg+xml;base64,' + icon;
  const icons = [...document.querySelectorAll('#chrome img, #lockup img')];
  for (const el of icons) el.src = imgURL;
  const identity = get('identity');
  for (const [i, label] of owner.entries()) {
    if (i) { const slash = document.createElement('span'); slash.textContent = '/'; identity.append(slash); }
    const text = document.createElement(i ? 'code' : 'b');
    text.textContent = label; identity.append(text);
  }
  window.addPlate = async (key, boxes, data) => {
    const img = new Image();
    img.src = 'data:image/png;base64,' + data;
    await img.decode();
    assets.set(key, { img, boxes });
  };
  const clamp = (x, a, b) => Math.max(a, Math.min(b, x));
  const center = r => ({ x:r.x+r.w/2, y:r.y+r.h/2 });
  const box = (el, x, y, w, h) => Object.assign(el.style,
    { left:x+'px', top:y+'px', width:w+'px', height:h+'px' });
  function caption(s) {
    const el = get('caption');
    if (el.dataset.phrase !== s.caption) {
      el.dataset.phrase = s.caption;
      el.replaceChildren();
      if (s.caption.includes('3000')) {
        const [first, last] = s.caption.split('3000');
        const code = document.createElement('code'); code.textContent = '3000';
        el.append(first, code, last);
      } else el.textContent = s.caption;
    }
    el.style.opacity = s.captionIn;
    el.style.transform = 'translateY(' + 6 * (1 - s.captionIn) + 'px)';
    identity.style.opacity = s.shot === 'owner' ? s.reveal : 0;
  }
  // Measure the question in its actual face. The number travels as one glyph run.
  caption({ caption:'What started the server on port 3000?', captionIn:1 });
  const number = get('caption').querySelector('code').getBoundingClientRect();
  window.paint = s => {
    caption(s);
    get('end').style.opacity = s.endAlpha;
    get('lockup').style.transform = 'scale(' + s.iconScale + ')';
    const win = get('window');
    win.style.transform = 'perspective(1400px) rotateY(' + s.tilt + 'deg) scale(' + s.push + ')';
    const { img, boxes } = assets.get(s.plate);
    const screen = get('screen');
    if (screen !== img) { img.id = 'screen'; screen.removeAttribute('id'); screen.replaceWith(img); }
    const target = boxes[s.target], field = boxes.field;
    let anchor = center(target);
    // Enter the owner close-up from precisely the preceding search composition.
    if (s.reveal !== undefined) {
      const from = center(field);
      anchor = { x:from.x+(anchor.x-from.x)*s.reveal, y:from.y+(anchor.y-from.y)*s.reveal };
    }
    const scale = Math.min(width / size.width * s.zoom, (width-32)/target.w,
      (height-32)/target.h);
    const x = clamp(width/2-anchor.x*scale+(s.pan || 0), Math.min(0, width-size.width*scale), 0);
    const y = clamp(height*.45-anchor.y*scale+s.lift, Math.min(0, height-size.height*scale), 0);
    camera.style.transform = 'translate(' + x + 'px,' + y + 'px) scale(' + scale + ')';
    box(focus, target.x-3, target.y-3, target.w+6, target.h+6);
    get('shade').style.opacity = s.plate === 'ports' && !s.cursor ? s.dim : 0;
    focus.style.boxShadow = '0 0 0 3000px rgba(4,13,18,' + (s.plate === 'ports' && !s.cursor ? 0 : s.dim) + ')';
    focus.style.borderColor = 'rgba(149,224,207,' + .78*s.outline + ')';

    detail.hidden = !s.overlay;
    get('veil').style.opacity = s.overlay === 'confirm' ? .52 : s.overlay === 'terminal' ? .45*s.overlayIn : 0;
    let cursorPoint;
    if (s.overlay) {
      const asset = assets.get(s.overlay), crop = asset.boxes.crop;
      const layer = asset.img;
      const zoom = Math.min((width-100)/crop.w, (height-60)/crop.h, s.overlay === 'toast' ? 1.85 : 1.42);
      let left = (width-crop.w*zoom)/2, top = (height-crop.h*zoom)/2 + 12*(1-s.overlayIn);
      if (s.overlay === 'menu') {
        const name = boxes.name;
        left = clamp(x + name.x*scale, 16, width-crop.w*zoom-16);
        top = clamp(y + (name.y+name.h)*scale + 10, 12, height-crop.h*zoom-12);
      }
      box(detail, left, top, crop.w, crop.h);
      detail.style.transform = 'scale(' + zoom + ')'; detail.style.opacity = s.overlayIn;
      if (detail.firstElementChild !== layer) detail.replaceChildren(layer);
      box(layer, -crop.x, -crop.y, size.width, size.height);
      if (s.cursor) {
        const c = center(asset.boxes[s.cursor.key]);
        cursorPoint = { x:left+(c.x-crop.x)*zoom, y:top+(c.y-crop.y)*zoom };
      }
    } else if (s.cursor) {
      const c = center(boxes[s.cursor.key]);
      cursorPoint = { x:x+c.x*scale, y:y+c.y*scale };
    }
    const token = get('transfer');
    token.style.opacity = 0;
    if (s.transfer !== undefined && s.transfer < 1) {
      const t = s.transfer, r = viewport.getBoundingClientRect();
      const destX = r.left + x + (field.x+14)*scale;
      const destY = r.top + y + (field.y+field.h/2)*scale - 8;
      const tx = number.x + (destX-number.x)*t;
      const ty = number.y + (destY-number.y)*t - 18*Math.sin(Math.PI*t);
      token.style.transform = 'translate('+tx+'px,'+ty+'px) scale('+(1-.66*t)+')';
      token.style.opacity = 1-t*t;
    }
    const arrow = get('cursor'), ripple = get('ripple');
    arrow.style.opacity = s.cursor?.alpha || 0;
    ripple.style.opacity = 0;
    if (cursorPoint) {
      const r = viewport.getBoundingClientRect();
      const px = r.left+cursorPoint.x, py = r.top+cursorPoint.y, c = s.cursor;
      arrow.style.transform = 'translate('+(px+c.dx)+'px,'+(py+c.dy)+'px) scale('+c.scale+')';
      if (c.ring !== null) {
        ripple.style.opacity = .8*(1-c.ring);
        ripple.style.transform = 'translate('+px+'px,'+py+'px) scale('+(.18+c.ring)+')';
      }
    }
  };
  return Promise.all(icons.map(el => el.decode())).then(() => true);
}
