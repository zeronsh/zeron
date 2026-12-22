-- Lane 06 fixture (audit 054): a design file whose layers carry the metadata
-- the reference editor writes: a DOM import (source page, tag, id, relative link, data-*),
-- a link that must never become one (javascript:), an Unsplash photo credit,
-- a note with its source, and a placeholder holding only Vu's private part.
-- Read by tests/file_format/test_p06_metadata.luau (through the file format converter) and
-- tests/p06_ext_test.luau (the inspector's Metadata section). Synthetic data.
return [==[
{
  "version": "2.26",
  "children": [
    { "type": "frame", "id": "page", "name": "Landing", "x": 0, "y": 0, "width": 1200, "height": 800, "layout": "none", "children": [
      { "type": "text", "id": "hero", "name": "Hero title", "content": "Ship faster", "x": 40, "y": 40,
        "metadata": { "type": "dom-import", "sourceUrl": "https://example.com/docs/start.html", "tag": "h1", "htmlId": "top", "href": "../pricing", "dataTestid": "hero-title", "dataTrack": "landing" } },
      { "type": "text", "id": "trap", "name": "Script link", "content": "Click", "x": 40, "y": 120,
        "metadata": { "type": "dom-import", "sourceUrl": "https://example.com/", "tag": "a", "href": "javascript:alert(1)" } },
      { "type": "rectangle", "id": "photo", "name": "Photo", "x": 40, "y": 200, "width": 320, "height": 200, "fill": "#cccccc",
        "metadata": { "type": "unsplash", "author": "Ada Example", "link": "https://unsplash.com/photos/abc" } },
      { "type": "rectangle", "id": "bare", "name": "No metadata", "x": 400, "y": 200, "width": 100, "height": 100, "fill": "#eeeeee" }
    ] },
    { "type": "note", "id": "memo", "x": 1300, "y": 0, "width": 250, "height": 219, "content": "Copy from the docs page", "color": "#C7F0C4",
      "metadata": { "type": "dom-import", "sourceUrl": "https://example.com/docs/" } }
  ]
}
]==]
