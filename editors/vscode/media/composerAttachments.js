'use strict';

// FR-5090 / UX-5091 / NFR-5094: composer-side image paste, pick, and validation.

(function (root, factory) {
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.DmuxComposerAttachments = factory();
  }
})(typeof self !== 'undefined' ? self : this, function () {
  const ALLOWED_MIME = ['image/png', 'image/jpeg', 'image/webp', 'image/gif'];
  const MAX_IMAGE_BYTES = 10 * 1024 * 1024;
  const MAX_ATTACHMENTS = 10;
  const ERROR_TYPE = 'Only PNG, JPEG, WebP, or GIF images are allowed.';
  const ERROR_SIZE = 'Image is larger than 10 MiB.';
  const ERROR_COUNT = 'You can attach at most 10 images.';
  const ERROR_EMPTY = 'Image is empty.';

  function bytesFrom(value) {
    if (!value) {
      return new Uint8Array(0);
    }
    if (value instanceof Uint8Array) {
      return value;
    }
    if (typeof Buffer !== 'undefined' && Buffer.isBuffer(value)) {
      return new Uint8Array(value);
    }
    if (Array.isArray(value)) {
      return Uint8Array.from(value);
    }
    return new Uint8Array(0);
  }

  function sniffImage(bytes) {
    const data = bytesFrom(bytes);
    if (data.length >= 8 &&
        data[0] === 0x89 && data[1] === 0x50 && data[2] === 0x4e && data[3] === 0x47 &&
        data[4] === 0x0d && data[5] === 0x0a && data[6] === 0x1a && data[7] === 0x0a) {
      return { ext: 'png', mime: 'image/png' };
    }
    if (data.length >= 3 && data[0] === 0xff && data[1] === 0xd8 && data[2] === 0xff) {
      return { ext: 'jpg', mime: 'image/jpeg' };
    }
    if (data.length >= 6) {
      const gif = String.fromCharCode(data[0], data[1], data[2], data[3], data[4], data[5]);
      if (gif === 'GIF87a' || gif === 'GIF89a') {
        return { ext: 'gif', mime: 'image/gif' };
      }
    }
    if (data.length >= 12 &&
        data[0] === 0x52 && data[1] === 0x49 && data[2] === 0x46 && data[3] === 0x46 &&
        data[8] === 0x57 && data[9] === 0x45 && data[10] === 0x42 && data[11] === 0x50) {
      return { ext: 'webp', mime: 'image/webp' };
    }
    return null;
  }

  function normalizeMime(mime) {
    const value = String(mime || '').toLowerCase().split(';')[0].trim();
    if (value === 'image/jpg') {
      return 'image/jpeg';
    }
    return value;
  }

  function validateImage(input) {
    const bytes = bytesFrom(input && input.bytes);
    const claimed = normalizeMime(input && input.mime);
    if (!bytes.length) {
      return { ok: false, error: ERROR_EMPTY };
    }
    if (bytes.length > MAX_IMAGE_BYTES) {
      return { ok: false, error: ERROR_SIZE };
    }
    const sniffed = sniffImage(bytes);
    if (!sniffed) {
      return { ok: false, error: ERROR_TYPE };
    }
    if (claimed && ALLOWED_MIME.indexOf(claimed) < 0) {
      return { ok: false, error: ERROR_TYPE };
    }
    if (claimed && claimed !== sniffed.mime) {
      return { ok: false, error: ERROR_TYPE };
    }
    return {
      ok: true,
      mime: sniffed.mime,
      ext: sniffed.ext,
      bytes: bytes,
      size: bytes.length,
      name: (input && input.name) || ('image.' + sniffed.ext),
    };
  }

  function clipboardImageItems(clipboard) {
    const items = [];
    const list = clipboard && clipboard.items ? clipboard.items : [];
    for (let i = 0; i < list.length; i += 1) {
      const item = list[i];
      if (!item) {
        continue;
      }
      const mime = normalizeMime(item.type);
      if (ALLOWED_MIME.indexOf(mime) >= 0 || mime.indexOf('image/') === 0) {
        items.push(item);
      }
    }
    return items;
  }

  function clipboardHasImage(clipboard) {
    return clipboardImageItems(clipboard).length > 0;
  }

  function createPendingStore() {
    let nextId = 1;
    const items = [];

    function snapshot() {
      return items.map(function (item) {
        return {
          id: item.id,
          mime: item.mime,
          name: item.name,
          size: item.size,
          previewUrl: item.previewUrl,
          bytes: item.bytes,
        };
      });
    }

    return {
      items: snapshot,
      count: function () {
        return items.length;
      },
      canSend: function (text) {
        return Boolean(String(text || '').trim()) || items.length > 0;
      },
      addValidated: function (validated, previewUrl) {
        if (!validated || !validated.ok) {
          return { ok: false, error: (validated && validated.error) || ERROR_TYPE };
        }
        if (items.length + 1 > MAX_ATTACHMENTS) {
          return { ok: false, error: ERROR_COUNT };
        }
        const record = {
          id: 'img-' + nextId,
          mime: validated.mime,
          name: validated.name,
          size: validated.size,
          bytes: validated.bytes,
          previewUrl: previewUrl || '',
        };
        nextId += 1;
        items.push(record);
        return { ok: true, item: record };
      },
      addBytes: function (input, previewUrl) {
        return this.addValidated(validateImage(input), previewUrl);
      },
      remove: function (id) {
        const index = items.findIndex(function (item) {
          return item.id === id;
        });
        if (index < 0) {
          return false;
        }
        items.splice(index, 1);
        return true;
      },
      clear: function () {
        items.splice(0, items.length);
      },
      payload: function () {
        return items.map(function (item) {
          return {
            mime: item.mime,
            name: item.name,
            size: item.size,
            bytes: Array.from(item.bytes),
          };
        });
      },
    };
  }

  function previewDataUrl(mime, bytes) {
    const data = bytesFrom(bytes);
    let binary = '';
    for (let i = 0; i < data.length; i += 1) {
      binary += String.fromCharCode(data[i]);
    }
    const base64 = typeof btoa === 'function'
      ? btoa(binary)
      : Buffer.from(data).toString('base64');
    return 'data:' + mime + ';base64,' + base64;
  }

  return {
    ALLOWED_MIME: ALLOWED_MIME,
    MAX_IMAGE_BYTES: MAX_IMAGE_BYTES,
    MAX_ATTACHMENTS: MAX_ATTACHMENTS,
    ERROR_TYPE: ERROR_TYPE,
    ERROR_SIZE: ERROR_SIZE,
    ERROR_COUNT: ERROR_COUNT,
    sniffImage: sniffImage,
    validateImage: validateImage,
    clipboardImageItems: clipboardImageItems,
    clipboardHasImage: clipboardHasImage,
    createPendingStore: createPendingStore,
    previewDataUrl: previewDataUrl,
    normalizeMime: normalizeMime,
  };
});
