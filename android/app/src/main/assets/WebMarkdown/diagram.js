// Runs only in the isolated drawing view. The document receives the SVG, never this runtime.
mermaid.initialize({ startOnLoad: false });

async function drawDiagram(source, id, dark) {
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: 'strict',
    suppressErrorRendering: true,
    theme: dark ? 'dark' : 'default',
    fontFamily: '-apple-system, "SF Pro Text", sans-serif',
    flowchart: { htmlLabels: false },
    maxTextSize: 40000,
    maxEdges: 400
  });
  const result = await mermaid.render('mmd' + id, source);
  return result.svg;
}
