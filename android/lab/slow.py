"""A slow or broken line in front of the lab's link port. Listens on 127.0.0.1 only.

  slow.py [LISTEN CONTROL TARGET]      31880 31881 31877

http://127.0.0.1:31881/delay=520   adds 520 ms to every round trip
                      /cut         ends all connections
                      /stall=1     keeps them open and passes nothing on, as a network that went away
                      /bytes       what went to the phone and came from it, and how many connections there were
"""
import asyncio
import sys

listen, control, target = (int(x) for x in (sys.argv[1:4] or (31880, 31881, 31877)))
delay, stalled, count, sizes, open_ends = 0.0, False, 0, [0, 0], set()


async def carry(reader, writer, side):
    loop = asyncio.get_running_loop()
    queue = asyncio.Queue()

    async def late():
        while (item := await queue.get()) is not None:
            due, data = item
            await asyncio.sleep(max(0, due - loop.time()))
            while stalled:
                await asyncio.sleep(0.05)
            writer.write(data)
            await writer.drain()
        writer.close()

    task = asyncio.create_task(late())
    try:
        while data := await reader.read(65536):
            sizes[side] += len(data)
            queue.put_nowait((loop.time() + delay / 2, data))
    except OSError:
        pass
    queue.put_nowait(None)
    try:
        await task
    except OSError:
        pass


async def phone(reader, writer):
    global count
    count += 1
    # The round trip of TCP's own beginning, which the emulator answers by itself.
    await asyncio.sleep(delay)
    try:
        far_reader, far_writer = await asyncio.open_connection("127.0.0.1", target)
    except OSError:
        writer.transport.abort()
        return
    ends = {writer.transport, far_writer.transport}
    open_ends.update(ends)
    await asyncio.gather(carry(reader, far_writer, 1), carry(far_reader, writer, 0), return_exceptions=True)
    open_ends.difference_update(ends)


async def command(reader, writer):
    global delay, stalled
    path = (await reader.readline()).split()[1].decode().strip("/")
    name, _, value = path.partition("=")
    answer = "ok"
    if name == "delay":
        delay = float(value) / 1000
    elif name == "stall":
        stalled = value == "1"
    elif name == "cut":
        for end in list(open_ends):
            end.abort()
    elif name == "bytes":
        answer = f"{sizes[0]} {sizes[1]} {count}"
    writer.write(f"HTTP/1.1 200 OK\r\nContent-Length: {len(answer)}\r\nConnection: close\r\n\r\n{answer}".encode())
    await writer.drain()
    writer.close()


async def main():
    servers = [await asyncio.start_server(phone, "127.0.0.1", listen), await asyncio.start_server(command, "127.0.0.1", control)]
    await asyncio.gather(*(s.serve_forever() for s in servers))


asyncio.run(main())
