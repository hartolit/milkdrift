<script lang="ts">
  import { untrack } from 'svelte';
  import type { CanvasState, GraphEdge, GraphNode, Point } from '../lib/canvas';
  let { canvas, nodes, edges, canAuthor, onselect, onconnect, ondropfile, onedge }: {
    canvas: CanvasState; nodes: GraphNode[]; edges: GraphEdge[]; canAuthor: boolean;
    onselect: (id: string, button: HTMLButtonElement) => void; onconnect: (source: string, target?: string) => void;
    ondropfile: (file: File, target: string) => void; onedge: (edge: GraphEdge) => void;
  } = $props();
  let surface: HTMLDivElement;
  let gesture: { kind: 'pan' | 'move' | 'wire'; id: string; origin: Point; start: Point; pointer: number } | null = null;
  let wire = $state<{ source: string; x: number; y: number } | null>(null);
  let suppressConnectorClick = false;
  const nodeWidth = 230;
  const point = (event: PointerEvent): Point => ({ x: event.clientX, y: event.clientY });

  const nodeCount = $derived(nodes.length);

  // Keep the user's zoom and pan. Only move as far as necessary to expose the
  // selected card after selection or a change in the space beside the editor.
  function reveal(id: string) {
    if (canvas.camera.automatic && frame(.68)) return;
    const node = nodes.find((entry) => entry.id === id)
      ?? (canvas.camera.automatic ? nodes.find(entry => entry.kind === 'task') : undefined);
    if (!node || !surface?.clientWidth || !surface.clientHeight) return;
    const { x, y, zoom } = canvas.camera;
    const inset = (start: number, size: number, extent: number, before: number, after: number) => {
      const room = extent - before - after;
      if (size > room) return (extent - size) / 2 - start;
      return Math.max(before, Math.min(start, extent - after - size)) - start;
    };
    const dx = inset(x + node.position.x * zoom, nodeWidth * zoom, surface.clientWidth, 20, 20);
    const dy = inset(y + node.position.y * zoom, 150 * zoom, surface.clientHeight, 68, 68);
    if (dx || dy) canvas.camera = { ...canvas.camera, x: x + dx, y: y + dy };
  }

  $effect(() => {
    const id = canvas.selected;
    const editing = canvas.inspector;
    if (!nodeCount || typeof ResizeObserver === 'undefined') return;
    if (!untrack(() => canvas.camera.automatic) && !editing) return;
    // Temporary status and recovery messages change the available height.
    // Reframing for each one would move the drawing under a stationary pointer.
    let width = surface.clientWidth;
    let height = window.innerHeight;
    const observer = new ResizeObserver(() => {
      if (!surface.clientWidth || (width === surface.clientWidth && height === window.innerHeight)) return;
      width = surface.clientWidth;
      height = window.innerHeight;
      reveal(editing ? id : '');
    });
    observer.observe(surface);
    untrack(() => reveal(editing ? id : ''));
    return () => observer.disconnect();
  });

  export function fit() { frame(0); }

  function frame(minimum: number) {
    if (!surface?.clientWidth || !surface.clientHeight || !nodes.length) return false;
    const left = Math.min(...nodes.map((node) => node.position.x)), top = Math.min(...nodes.map((node) => node.position.y));
    const width = Math.max(...nodes.map((node) => node.position.x + nodeWidth)) - left;
    const height = Math.max(...nodes.map((node) => node.position.y + 150)) - top;
    const zoom = Math.max(.001, Math.min(1, (surface.clientWidth - 56) / width, (surface.clientHeight - 128) / height));
    if (zoom < minimum) return false;
    canvas.camera = { x: (surface.clientWidth - width * zoom) / 2 - left * zoom, y: (surface.clientHeight - height * zoom) / 2 - top * zoom, zoom, automatic: minimum > 0 };
    return true;
  }

  function zoom(delta: number) {
    const previous = canvas.camera.zoom, next = Math.max(.001, Math.min(1.75, previous + delta));
    const x = surface.clientWidth / 2, y = surface.clientHeight / 2;
    canvas.camera = { x: x - (x - canvas.camera.x) * next / previous, y: y - (y - canvas.camera.y) * next / previous, zoom: next };
  }

  function actualSize() {
    const selected = nodes.find(node => node.id === canvas.selected);
    if (!selected) return zoom(1 - canvas.camera.zoom);
    canvas.camera = {
      x: (surface.clientWidth - nodeWidth) / 2 - selected.position.x,
      y: (surface.clientHeight - 150) / 2 - selected.position.y,
      zoom: 1,
    };
  }

  function begin(event: PointerEvent, kind: 'pan' | 'move' | 'wire', id = '') {
    if (event.button !== 0) return;
    if (kind === 'pan' && event.target !== surface && !(event.target instanceof SVGElement)) return;
    const node = nodes.find((item) => item.id === id);
    gesture = { kind, id, pointer: event.pointerId, start: point(event), origin: kind === 'pan' ? { ...canvas.camera } : node?.position ?? { x: 0, y: 0 } };
    if (kind !== 'wire') surface.setPointerCapture(event.pointerId);
    if (kind !== 'pan') event.stopPropagation();
  }

  function move(event: PointerEvent) {
    if (!gesture || gesture.pointer !== event.pointerId) return;
    const dx = event.clientX - gesture.start.x, dy = event.clientY - gesture.start.y;
    if (gesture.kind === 'pan') canvas.camera = { ...canvas.camera, automatic: false, x: gesture.origin.x + dx, y: gesture.origin.y + dy };
    else if (gesture.kind === 'move') canvas.positions[gesture.id] = { x: Math.max(-2000, Math.min(12000, gesture.origin.x + dx / canvas.camera.zoom)), y: Math.max(-2000, Math.min(12000, gesture.origin.y + dy / canvas.camera.zoom)) };
    else {
      if (Math.hypot(dx, dy) < 5) return;
      if (!surface.hasPointerCapture(event.pointerId)) surface.setPointerCapture(event.pointerId);
      const bounds = surface.getBoundingClientRect();
      wire = { source: gesture.id, x: (event.clientX - bounds.left - canvas.camera.x) / canvas.camera.zoom, y: (event.clientY - bounds.top - canvas.camera.y) / canvas.camera.zoom };
    }
  }

  function end(event: PointerEvent) {
    if (!gesture || gesture.pointer !== event.pointerId) return;
    const completed = gesture;
    gesture = null; wire = null;
    if (surface.hasPointerCapture(event.pointerId)) surface.releasePointerCapture(event.pointerId);
    if (canAuthor && completed.kind === 'wire' && Math.hypot(event.clientX - completed.start.x, event.clientY - completed.start.y) > 5) {
      suppressConnectorClick = true;
      setTimeout(() => { suppressConnectorClick = false; }, 0);
      const target = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>('[data-node]')?.dataset.node;
      if (target && target !== completed.id) onconnect(completed.id, target);
    }
  }

  function path(edge: GraphEdge): string {
    const source = nodes.find((node) => node.id === edge.source), target = nodes.find((node) => node.id === edge.target);
    if (!source || !target) return '';
    const x1 = source.position.x + nodeWidth, y1 = source.position.y + 64, x2 = target.position.x, y2 = target.position.y + 64;
    const bend = Math.max(55, Math.abs(x2 - x1) * .45);
    return `M ${x1} ${y1} C ${x1 + bend} ${y1}, ${x2 - bend} ${y2}, ${x2} ${y2}`;
  }
</script>

<div class="graph-shell">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (The canvas supports keyboard pan and zoom; every card and connection also has normal button/list controls.) -->
  <div class="graph-surface" bind:this={surface} role="region" aria-label="Workflow canvas" tabindex="0" onpointerdown={(event) => begin(event, 'pan')} onpointermove={move} onpointerup={end} onpointercancel={() => { gesture = null; wire = null; }} onwheel={(event) => { event.preventDefault(); if (event.ctrlKey || event.metaKey) zoom(event.deltaY < 0 ? .1 : -.1); else canvas.camera = { ...canvas.camera, automatic: false, x: canvas.camera.x - event.deltaX, y: canvas.camera.y - event.deltaY }; }} onkeydown={(event) => {
    if (event.target !== surface) return;
    if (event.key === '+' || event.key === '=') zoom(.1);
    else if (event.key === '-') zoom(-.1);
    else if (event.key === '0') actualSize();
    else if (event.key === 'Home') fit();
    else if (event.key.startsWith('Arrow')) canvas.camera = { ...canvas.camera, automatic: false, x: canvas.camera.x + (event.key === 'ArrowLeft' ? 80 : event.key === 'ArrowRight' ? -80 : 0), y: canvas.camera.y + (event.key === 'ArrowUp' ? 80 : event.key === 'ArrowDown' ? -80 : 0) };
    else return;
    event.preventDefault();
  }}>
    <div class="graph-plane" style={`transform:translate(${canvas.camera.x}px,${canvas.camera.y}px) scale(${canvas.camera.zoom})`}>
      <svg class="graph-wires" aria-hidden="true" width="1" height="1">
        <defs><marker id="connection-arrow" markerWidth="7" markerHeight="7" refX="5" refY="3" orient="auto"><path d="M0,0 L6,3 L0,6" fill="none" stroke="currentColor" /></marker></defs>
        {#each edges as edge (edge.id)}<path class:draft-wire={edge.draft} class:outcome-wire={edge.binding?.kind === 'settled_outcome'} d={path(edge)} marker-end="url(#connection-arrow)" />{/each}
        {#if wire}{@const source = nodes.find((node) => node.id === wire!.source)}{#if source}<path class="drawing-wire" d={`M${source.position.x + nodeWidth},${source.position.y + 64} L${wire.x},${wire.y}`} />{/if}{/if}
      </svg>
      {#each nodes as node (node.id)}
        <article class="graph-node {node.kind}" class:is-selected={canvas.selected === node.id && canvas.inspector} class:is-draft={node.draft} data-node={node.id} style={`left:${node.position.x}px;top:${node.position.y}px`}
          ondragover={(event) => { if (canAuthor && node.kind === 'task') event.preventDefault(); }}
          ondrop={(event) => { event.preventDefault(); const file = event.dataTransfer?.files[0]; if (canAuthor && file && node.kind === 'task') ondropfile(file, node.id); }}>
          <button class="node-move" aria-label={`Move ${node.label}`} title="Drag to arrange. Layout does not change execution." onpointerdown={(event) => begin(event, 'move', node.id)} onkeydown={(event) => {
            if (!event.key.startsWith('Arrow')) return; event.preventDefault();
            canvas.positions[node.id] = { x: node.position.x + (event.key === 'ArrowLeft' ? -30 : event.key === 'ArrowRight' ? 30 : 0), y: node.position.y + (event.key === 'ArrowUp' ? -30 : event.key === 'ArrowDown' ? 30 : 0) };
          }}>⠿</button>
          <button class="node-content" aria-label={`${node.label} · ${node.draft ? 'Unsaved changes' : node.status ?? node.state}`} aria-pressed={canvas.selected === node.id && canvas.inspector} onclick={(event) => onselect(node.id, event.currentTarget)}><span class="node-type">{node.kind === 'task' ? 'Task' : node.kind === 'boundary' ? 'Outside this page' : 'Input'}{#if node.draft}<span>Unsaved</span>{/if}</span><strong>{node.label}</strong><span class="node-description">{node.detail}</span><span class="node-state {node.state}"><span aria-hidden="true">●</span> {node.state === 'draft' ? 'Draft' : node.state === 'source' ? node.kind === 'boundary' ? 'Outside this page' : edges.some(edge => edge.source === node.id) ? 'Connected' : 'Ready to connect' : node.status ?? node.state}</span></button>
          {#if canAuthor && node.kind !== 'boundary'}<button class="node-port" aria-label={`Connect from ${node.label}`} title="Drag to a task, or choose a destination" onpointerdown={(event) => begin(event, 'wire', node.id)} onclick={() => { if (suppressConnectorClick) suppressConnectorClick = false; else onconnect(node.id); }}><span aria-hidden="true"></span></button>{/if}
        </article>
      {/each}
    </div>
  </div>
  <div class="camera-controls" aria-label="Canvas controls">
    <button aria-label="Zoom out" onclick={() => zoom(-.1)}>−</button>
    <button class="zoom-level" title="Zoom to 100% and center the selected card (0)" onclick={actualSize}>
      {(canvas.camera.zoom * 100).toLocaleString(undefined, { maximumFractionDigits: 1 })}%
    </button>
    <button aria-label="Zoom in" onclick={() => zoom(.1)}>+</button>
    <button onclick={fit}>Fit</button>
  </div>
  {#if canvas.camera.automatic && canvas.camera.zoom === 1 && !canvas.inspector && nodeCount <= 2}
    <p class="canvas-hint">Drag the background to pan · {#if canAuthor}Connect from a card’s ○ · {/if}Layout does not set execution order</p>
  {/if}
  <details class="canvas-connections"><summary>Connections ({edges.length})</summary>{#each edges as edge (edge.id)}<button onclick={() => onedge(edge)}>{nodes.find((node) => node.id === edge.source)?.label} → {nodes.find((node) => node.id === edge.target)?.label}<small>{edge.label}{edge.draft ? ' · Unsaved' : ''}</small></button>{:else}<p class="field-hint">No connections. A task can work from instructions alone.</p>{/each}</details>
</div>
