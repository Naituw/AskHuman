// Generated from src/lib/markdownHtml.ts (sha256 e93d5f17c033ae16816b67416b76c885e8af6c6c3f5dba06d1720d58bcc1e232) by ios/Tools/web-markdown/build-markdown-html.mjs.
var AHMarkdownHtml = (function(exports) {
	Object.defineProperty(exports, Symbol.toStringTag, { value: "Module" });
	//#region src/lib/markdownHtml.ts
	var inline = new Set("br b strong i em s strike del ins kbd code samp var tt sub sup q span ruby rp rt details summary a img picture".split(" "));
	var block = new Set("p div section h1 h2 h3 h4 h5 h6 hr blockquote pre ol ul li dl dt dd table thead tbody tfoot tr th td".split(" "));
	var tags = /<!--[\s\S]*?-->|<(\/?)([a-z][a-z0-9-]*)(?=[\s/>])((?:[^"'<>]|"[^"]*"|'[^']*')*)>/gi;
	var voids = /* @__PURE__ */ new Set([
		"br",
		"hr",
		"img"
	]);
	function columnLabel(cell) {
		if (!cell.querySelector("br")) return cell.textContent ?? "";
		const copy = cell.cloneNode(true);
		copy.querySelectorAll("br").forEach((br) => br.replaceWith(" "));
		return (copy.textContent ?? "").trim().replace(/\s+/g, " ");
	}
	function wrapTables(html) {
		const template = document.createElement("template");
		template.innerHTML = html;
		template.content.querySelectorAll("table[data-md-raw]").forEach((table) => wrapTable(table));
		return template.innerHTML;
	}
	function wrapTable(table) {
		const raw = table.hasAttribute("data-md-raw");
		table.removeAttribute("data-md-raw");
		if (table.parentElement?.closest("table")) return;
		const head = table.tHead?.rows[0];
		let cols = 0;
		for (const row of table.rows) cols = Math.max(cols, Array.from(row.cells).reduce((n, cell) => n + cell.colSpan, 0));
		const rows = Array.from(table.tBodies).reduce((n, body) => n + body.rows.length, 0);
		const wrapper = document.createElement("div");
		wrapper.className = "table-block";
		wrapper.dataset.cols = String(cols);
		wrapper.dataset.rows = String(rows);
		const scroll = document.createElement("div");
		scroll.className = "table-scroll";
		table.replaceWith(wrapper);
		wrapper.append(scroll);
		scroll.append(table);
		if (raw) {
			const clean = table.cloneNode(true);
			for (const el of clean.querySelectorAll("*")) {
				if (el.dataset.localLink) el.setAttribute("href", el.dataset.localLink);
				if (el.dataset.localImage) el.setAttribute("src", el.dataset.localImage);
				for (const attr of el.getAttributeNames()) if (attr.startsWith("data-") || attr === "class") el.removeAttribute(attr);
			}
			wrapper.dataset.htmlTable = clean.outerHTML;
		}
		if (head && table.tHead.rows.length === 1 && !table.tFoot && !table.querySelector("[rowspan], [colspan], table") && Array.from(table.rows).every((row) => row.cells.length === cols)) {
			const labels = Array.from(head.cells, columnLabel);
			for (const body of table.tBodies) for (const row of body.rows) for (const cell of row.cells) cell.dataset.colLabel = labels[cell.cellIndex];
		} else table.setAttribute("data-grid-only", "");
	}
	function install(md) {
		const { escapeHtml } = md.utils;
		const { parseLinkDestination } = md.helpers;
		md.helpers.parseLinkDestination = (source, start, max) => {
			const result = parseLinkDestination(source, start, max);
			if (!result.ok) return result;
			const bracket = source[start] === "<" ? 1 : 0;
			const raw = source.slice(start + bracket, result.pos - bracket);
			if (/^[a-z]:\\/i.test(raw) && raw.includes("\\.")) result.str = md.utils.unescapeAll(raw.replaceAll("\\.", "\\\\."));
			return result;
		};
		let picture;
		function render(raw, isBlock, original, env) {
			const Token = original.constructor;
			let result = "";
			let end = 0;
			const text = (s) => escapeHtml(s).replace(/&amp;((?:#\d+|#x[\da-f]+|[a-z][a-z\d]+);)/gi, "&$1");
			for (const match of raw.matchAll(tags)) {
				result += text(raw.slice(end, match.index));
				end = match.index + match[0].length;
				if (!match[2]) continue;
				const name = match[2].toLowerCase();
				if (name === "picture") picture = match[1] ? void 0 : {};
				if (name === "source" && picture) {
					const template = document.createElement("template");
					template.innerHTML = "<span" + match[3] + "></span>";
					const attrs = template.content.firstElementChild;
					const media = attrs.getAttribute("media")?.replace(/\s/g, "").toLowerCase();
					const src = attrs.getAttribute("srcset")?.trim();
					const mode = media === "(prefers-color-scheme:dark)" ? "dark" : media === "(prefers-color-scheme:light)" ? "light" : null;
					if (mode && src && !/[,\s]/.test(src) && !/^(?:[a-z][\w+.-]*:|\/\/)/i.test(src)) picture[mode] ??= md.normalizeLink(src);
					continue;
				}
				if (!inline.has(name) && !(isBlock && block.has(name))) {
					result += escapeHtml(match[0]);
					continue;
				}
				const close = !!match[1];
				if (close && voids.has(name)) continue;
				const type = name === "a" ? close ? "link_close" : "link_open" : name === "img" ? "image" : "tag";
				const token = new Token(type, name, close ? -1 : voids.has(name) ? 0 : 1);
				if (name === "table" && !close) token.attrSet("data-md-raw", "");
				if (!close && (match[3].trim() || name === "img" || name === "a")) {
					const template = document.createElement("template");
					template.innerHTML = "<span" + match[3] + "></span>";
					const attrs = template.content.firstElementChild;
					if (attrs.getAttributeNames().some((n) => n.startsWith("on"))) {
						result += escapeHtml(match[0]);
						continue;
					}
					const align = attrs.getAttribute("align");
					if (align && /^(left|center|right)$/i.test(align)) token.attrSet("align", align);
					const dir = attrs.getAttribute("dir");
					if (dir && /^(ltr|rtl|auto)$/i.test(dir)) token.attrSet("dir", dir);
					if (name === "details" && attrs.hasAttribute("open")) token.attrSet("open", "");
					const numeric = name === "ol" ? ["start"] : name === "td" || name === "th" ? ["colspan", "rowspan"] : name === "img" ? ["width", "height"] : [];
					for (const key of numeric) {
						const value = attrs.getAttribute(key);
						if (value && /^\d+$/.test(value)) token.attrSet(key, value);
					}
					if (name === "a" || name === "img") {
						const key = name === "a" ? "href" : "src";
						const url = md.normalizeLink((attrs.getAttribute(key) ?? "").trim());
						if (url && md.validateLink(url)) token.attrSet(key, url);
						else if (name === "img") {
							result += escapeHtml(attrs.getAttribute("alt") ?? "");
							continue;
						}
						const title = attrs.getAttribute("title");
						if (title) token.attrSet("title", title);
						if (name === "img") {
							token.meta = picture;
							picture = void 0;
							token.content = attrs.getAttribute("alt") ?? "";
							token.attrSet("alt", "");
							const alt = new Token("text", "", 0);
							alt.content = token.content;
							token.children = [alt];
						}
					}
				}
				const rule = md.renderer.rules[type];
				result += rule ? rule([token], 0, md.options, env, md.renderer) : md.renderer.renderToken([token], 0, md.options);
			}
			return result + text(raw.slice(end));
		}
		md.renderer.rules.html_inline = (tokens, i, _opts, env) => render(tokens[i].content, false, tokens[i], env);
		md.renderer.rules.html_block = (tokens, i, _opts, env) => render(tokens[i].content, true, tokens[i], env);
		md.options.html = true;
		const renderMarkdown = md.render.bind(md);
		md.render = (source, env) => {
			picture = void 0;
			const html = renderMarkdown(source, env);
			return html.includes("<table data-md-raw") ? wrapTables(html) : html;
		};
	}
	//#endregion
	exports.columnLabel = columnLabel;
	exports.install = install;
	exports.wrapTable = wrapTable;
	return exports;
})({});
