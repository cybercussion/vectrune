// ============================================================================
// Generic Undo/Redo History Manager for Rune-Web Applications
//
// Exposes `history.checkpoint(keys, max?)`, `history.undo()`, `history.redo()`,
// `history.clear()`, plus reactive readouts `history.can_undo`, `history.can_redo`,
// `history.undo_count`, `history.redo_count`.
// ============================================================================

export interface HistoryEntry {
  keys: string[];
  snapshot: Record<string, unknown>;
}

export class StateHistory {
  private undoStack: HistoryEntry[] = [];
  private redoStack: HistoryEntry[] = [];

  private deepClone<T>(value: T): T {
    if (value === undefined) return value;
    try {
      return JSON.parse(JSON.stringify(value));
    } catch {
      return value;
    }
  }

  private capture(state: Record<string, unknown>, keys: string[]): HistoryEntry {
    const snapshot: Record<string, unknown> = {};
    for (const k of keys) {
      snapshot[k] = this.deepClone(state[k]);
    }
    return { keys: [...keys], snapshot };
  }

  private restore(state: Record<string, unknown>, entry: HistoryEntry): void {
    for (const k of entry.keys) {
      state[k] = this.deepClone(entry.snapshot[k]);
    }
  }

  checkpoint(state: Record<string, unknown>, keys: string[], maxEntries = 50): void {
    const cleanKeys = keys.map(k => String(k).trim()).filter(Boolean);
    if (cleanKeys.length === 0) return;
    this.undoStack.push(this.capture(state, cleanKeys));
    const cap = Math.max(1, Math.min(500, Math.round(maxEntries)));
    if (this.undoStack.length > cap) {
      this.undoStack.splice(0, this.undoStack.length - cap);
    }
    this.redoStack = [];
  }

  pushEntry(entry: HistoryEntry, maxEntries = 50): void {
    if (!entry || !Array.isArray(entry.keys) || entry.keys.length === 0) return;
    this.undoStack.push({
      keys: [...entry.keys],
      snapshot: this.deepClone(entry.snapshot),
    });
    const cap = Math.max(1, Math.min(500, Math.round(maxEntries)));
    if (this.undoStack.length > cap) {
      this.undoStack.splice(0, this.undoStack.length - cap);
    }
    this.redoStack = [];
  }

  captureOnly(state: Record<string, unknown>, keys: string[]): HistoryEntry {
    return this.capture(state, keys.map(k => String(k).trim()).filter(Boolean));
  }

  undo(state: Record<string, unknown>): boolean {
    const prev = this.undoStack.pop();
    if (!prev) return false;
    this.redoStack.push(this.capture(state, prev.keys));
    this.restore(state, prev);
    return true;
  }

  redo(state: Record<string, unknown>): boolean {
    const next = this.redoStack.pop();
    if (!next) return false;
    this.undoStack.push(this.capture(state, next.keys));
    this.restore(state, next);
    return true;
  }

  clear(): void {
    this.undoStack = [];
    this.redoStack = [];
  }

  get can_undo(): boolean {
    return this.undoStack.length > 0;
  }

  get can_redo(): boolean {
    return this.redoStack.length > 0;
  }

  get undo_count(): number {
    return this.undoStack.length;
  }

  get redo_count(): number {
    return this.redoStack.length;
  }

  view(): { can_undo: boolean; can_redo: boolean; undo_count: number; redo_count: number } {
    return {
      can_undo: this.can_undo,
      can_redo: this.can_redo,
      undo_count: this.undo_count,
      redo_count: this.redo_count,
    };
  }
}
