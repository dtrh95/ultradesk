import {
  AfterViewInit,
  ChangeDetectionStrategy,
  Component,
  computed,
  ElementRef,
  inject,
  OnDestroy,
  signal,
  ViewChild,
} from '@angular/core';
import { UltraDeskSessionFacade } from '../../../application/facade/ultradesk-session.facade';
import { Point2D } from '../../../domain/models/input.model';
import {
  computeCanvasContentRect,
  projectClientPointToCanvas,
  projectRemoteCursorToStage,
  RemoteCursorOverlayProjection,
  resolveMouseButton,
} from '../../../domain/services/keymap.domain-service';

interface RemoteCursorOverlayView extends RemoteCursorOverlayProjection {
  readonly pngBase64: string;
}

const HIDDEN_CURSOR_VIEW: RemoteCursorOverlayView = {
  visible: false,
  left: 0,
  top: 0,
  width: 0,
  height: 0,
  hotX: 0,
  hotY: 0,
  pngBase64: '',
};

@Component({
  selector: 'ud-canvas-stage',
  standalone: true,
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    <div #stageEl class="canvas-stage">
      <canvas
        #screenCanvas
        tabindex="0"
        id="screen"
        width="1280"
        height="720"
        (pointermove)="onPointerMove($event)"
        (pointerdown)="onPointerDown($event)"
        (pointerup)="onPointerUp($event)"
        (contextmenu)="onContextMenu($event)"
        (blur)="facade.releaseAllInputs()"
      ></canvas>
      @if (remoteCursorOverlay(); as rc) {
        @if (rc.visible) {
          <div
            id="remoteCursorOverlay"
            class="remote-cursor-overlay"
            aria-hidden="true"
            [style.transform]="'translate3d(' + rc.left + 'px, ' + rc.top + 'px, 0)'"
          >
            @if (rc.pngBase64) {
              <img
                class="remote-cursor-img"
                [src]="'data:image/png;base64,' + rc.pngBase64"
                [style.width.px]="rc.width"
                [style.height.px]="rc.height"
                alt=""
              />
            } @else {
              <span
                class="remote-cursor-ring"
                [style.left.px]="rc.hotX"
                [style.top.px]="rc.hotY"
              ></span>
              <svg
                class="remote-cursor-svg"
                [attr.width]="rc.width"
                [attr.height]="rc.height"
                viewBox="0 0 24 24"
              >
                <path
                  d="M2 2 L2 20 L7.2 15.2 L11.4 22 L14.4 20.3 L10.2 13.5 L17.5 13.5 Z"
                  fill="#ffffff"
                  stroke="#111827"
                  stroke-width="1.8"
                  stroke-linejoin="round"
                />
              </svg>
            }
          </div>
        }
      }
    </div>
  `,
})
export class CanvasStageComponent implements AfterViewInit, OnDestroy {
  @ViewChild('stageEl', { static: true })
  private readonly stageElRef!: ElementRef<HTMLDivElement>;

  @ViewChild('screenCanvas', { static: true })
  private readonly screenCanvasRef!: ElementRef<HTMLCanvasElement>;

  protected readonly facade = inject(UltraDeskSessionFacade);

  private readonly layoutTick = signal(0);
  private resizeObserver: ResizeObserver | null = null;

  protected readonly remoteCursorOverlay = computed<RemoteCursorOverlayView>(() => {
    this.layoutTick();
    const show = this.facade.store.showRemoteCursor();
    const snap = this.facade.store.snapshot();
    if (!show || !snap || snap.frames <= 0 || !snap.cursor_has_position) {
      return HIDDEN_CURSOR_VIEW;
    }
    const canvas = this.screenCanvasRef?.nativeElement;
    const stage = this.stageElRef?.nativeElement;
    if (!canvas || !stage) {
      return HIDDEN_CURSOR_VIEW;
    }
    const canvasRect = canvas.getBoundingClientRect();
    const stageRect = stage.getBoundingClientRect();
    if (
      canvasRect.width <= 0 ||
      canvasRect.height <= 0 ||
      stageRect.width <= 0 ||
      stageRect.height <= 0
    ) {
      return HIDDEN_CURSOR_VIEW;
    }
    const projection = computeCanvasContentRect(canvasRect, canvas.width, canvas.height);
    const hasPng = Boolean(snap.cursor_png_base64);
    const projected = projectRemoteCursorToStage(
      snap.cursor_x,
      snap.cursor_y,
      hasPng ? snap.cursor_hot_x : 0,
      hasPng ? snap.cursor_hot_y : 0,
      hasPng ? snap.cursor_width : 0,
      hasPng ? snap.cursor_height : 0,
      projection,
      stageRect.left,
      stageRect.top,
    );
    if (!projected.visible) {
      return HIDDEN_CURSOR_VIEW;
    }
    return {
      ...projected,
      pngBase64: snap.cursor_png_base64,
    };
  });

  private pendingMove: Point2D | null = null;
  private moveTimer: ReturnType<typeof setTimeout> | null = null;
  private moveInFlight = false;
  private lastMove = 0;
  private lastPtX = -1;
  private lastPtY = -1;

  private readonly windowResizeListener = (): void => {
    this.layoutTick.update((v) => v + 1);
  };

  private readonly wheelListener = (event: WheelEvent): void => {
    event.preventDefault();
    this.facade.sendInput({
      type: 'wheel',
      delta: event.deltaY > 0 ? -120 : 120,
    });
  };

  ngAfterViewInit(): void {
    const canvas = this.screenCanvasRef.nativeElement;
    const stageEl = this.stageElRef.nativeElement;
    this.facade.registerCanvas(canvas);
    canvas.addEventListener('wheel', this.wheelListener, { passive: false });
    if (typeof ResizeObserver === 'function') {
      this.resizeObserver = new ResizeObserver(() => {
        this.layoutTick.update((v) => v + 1);
      });
      this.resizeObserver.observe(stageEl);
      this.resizeObserver.observe(canvas);
    }
    window.addEventListener('resize', this.windowResizeListener);
  }

  ngOnDestroy(): void {
    const canvas = this.screenCanvasRef.nativeElement;
    canvas.removeEventListener('wheel', this.wheelListener);
    this.resizeObserver?.disconnect();
    this.resizeObserver = null;
    window.removeEventListener('resize', this.windowResizeListener);
    if (this.moveTimer) {
      clearTimeout(this.moveTimer);
      this.moveTimer = null;
    }
  }

  protected onPointerMove(event: PointerEvent): void {
    this.pendingMove = this.pointFromEvent(event);
    this.scheduleMove();
  }

  protected onPointerDown(event: PointerEvent): void {
    event.preventDefault();
    const canvas = this.screenCanvasRef.nativeElement;
    canvas.focus();
    try {
      canvas.setPointerCapture(event.pointerId);
    } catch {
      void 0;
    }
    const button = resolveMouseButton(event.button);
    if (button) {
      if (this.moveTimer) {
        clearTimeout(this.moveTimer);
        this.moveTimer = null;
      }
      this.pendingMove = null;
      const pt = this.pointFromEvent(event);
      this.lastMove = performance.now();
      this.lastPtX = pt.x;
      this.lastPtY = pt.y;
      this.facade.sendInput({ type: 'move', x: pt.x, y: pt.y });
      this.facade.sendInput({ type: 'button', button, down: true });
      this.facade.trackButtonDown(button);
    }
  }

  protected onPointerUp(event: PointerEvent): void {
    const canvas = this.screenCanvasRef.nativeElement;
    try {
      canvas.releasePointerCapture(event.pointerId);
    } catch {
      void 0;
    }
    const button = resolveMouseButton(event.button);
    if (button) {
      this.facade.sendInput({ type: 'button', button, down: false });
      this.facade.trackButtonUp(button);
    }
  }

  protected onContextMenu(event: MouseEvent): void {
    event.preventDefault();
  }

  private pointFromEvent(event: PointerEvent): Point2D {
    const canvas = this.screenCanvasRef.nativeElement;
    const rect = canvas.getBoundingClientRect();
    const projection = computeCanvasContentRect(rect, canvas.width, canvas.height);
    return projectClientPointToCanvas(event.clientX, event.clientY, projection);
  }

  private flushMove(): void {
    if (this.moveTimer) {
      clearTimeout(this.moveTimer);
      this.moveTimer = null;
    }
    if (!this.pendingMove || this.moveInFlight) {
      return;
    }
    const pt = this.pendingMove;
    this.pendingMove = null;
    if (pt.x === this.lastPtX && pt.y === this.lastPtY) {
      return;
    }
    this.lastMove = performance.now();
    this.lastPtX = pt.x;
    this.lastPtY = pt.y;
    const handledViaIpc = this.facade.sendMoveEvent(pt.x, pt.y, () => {
      this.moveInFlight = false;
      if (this.pendingMove) {
        this.scheduleMove();
      }
    });
    if (!handledViaIpc) {
      this.moveInFlight = true;
    }
  }

  private scheduleMove(): void {
    if (!this.pendingMove || this.moveInFlight) {
      return;
    }
    const elapsed = performance.now() - this.lastMove;
    if (elapsed >= 16) {
      this.flushMove();
    } else if (!this.moveTimer) {
      this.moveTimer = setTimeout(() => this.flushMove(), Math.max(4, Math.ceil(16 - elapsed)));
    }
  }
}
