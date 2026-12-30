export class WriteMeter {
  private written = 0;
  private alarms = 0;
  private last?: SqlStorageCursor<Record<string, SqlStorageValue>>;

  constructor(private readonly inner: SqlStorage) {}

  exec<T extends Record<string, SqlStorageValue>>(query: string, ...bindings: unknown[]): SqlStorageCursor<T> {
    this.settle();
    const cursor = this.inner.exec<T>(query, ...bindings);
    this.last = cursor as unknown as SqlStorageCursor<Record<string, SqlStorageValue>>;
    return cursor;
  }

  alarm(): void {
    this.alarms += 1;
  }

  snapshot(): { rows: number; alarms: number } {
    this.settle();
    return { rows: this.written, alarms: this.alarms };
  }

  private settle(): void {
    if (this.last === undefined) return;
    this.written += this.last.rowsWritten;
    this.last = undefined;
  }
}
