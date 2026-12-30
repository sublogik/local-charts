export interface JournalDB {
  query(sql: string, ...values: (string | number | ArrayBufferView)[]): Record<string, unknown>[]
  atomic<T>(work: () => T): T
}
export function authorized(request: Request, token?: string): boolean
export function initialize(db: JournalDB): void
export function exchange(request: Request, db: JournalDB): Promise<Response>
export function reply(status: number): Response
