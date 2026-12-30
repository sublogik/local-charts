package com.sublogik.localcharts.link

import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.security.MessageDigest
import java.util.Base64
import java.util.concurrent.CountDownLatch
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit.SECONDS

class DialerTest {
    private val queue = LinkedBlockingQueue<() -> Unit>()
    private val later = LinkedBlockingQueue<() -> Unit>()
    private val loop = object : Loop {
        override val elapsed = 0L
        override val wall = 0L
        override fun post(work: () -> Unit) { queue.add(work) }
        override fun after(ms: Long, work: () -> Unit): Loop.Later {
            later.add(work)
            return Loop.Later { later.remove(work) }
        }
    }

    private class Stream : Raw, Line {
        override val output = ByteArrayOutputStream()
        private lateinit var response: InputStream
        val reply = CountDownLatch(1)
        override val input: InputStream get() {
            check(reply.await(5, SECONDS))
            return response
        }
        @Volatile var closed = false
        override fun close() { closed = true }
        override fun write(bytes: ByteArray) {
            output.write(bytes)
            val nonce = bytes.toString(Charsets.US_ASCII).substringAfter("Sec-WebSocket-Key: ").substringBefore("\r\n")
            val digest = MessageDigest.getInstance("SHA-1").digest((nonce + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").toByteArray())
            response = ("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n" +
                "Sec-WebSocket-Accept: ${Base64.getEncoder().encodeToString(digest)}\r\n\r\n").byteInputStream()
        }
    }

    @Test fun aCancelledWakeDoesNotStartTheFallbackBehindTheLan() {
        val routes = listOf("192.168.1.20", "100.64.0.1").map { Address.read(it)!! }
        var started = false
        val call = Call(routes, 31877, ByteArray(32), ByteArray(32), hurry = true) { started = true }
        // Hold the LAN handshake until close. Advance the fallback timer by hand.
        val hold = CountDownLatch(1)
        Dialer(loop, null, lan = { _, _, _ -> Stream() }) { raw, _ ->
            check(hold.await(5, SECONDS))
            raw as Stream
        }.use { dialer ->
            val attempt = dialer.dial(call, { fail() }, { fail() })
            assertTrue("even a hurried dial gives the LAN a head start", queue.isEmpty())
            later.remove()()
            assertFalse("the fallback is ready to start", queue.isEmpty())
            attempt.cancel()
            queue.forEach { it() }
            assertFalse(started)
        }
    }

    @Test fun aQueuedConnectionDoesNoWorkOnceTheDialWasCancelledOrWon() {
        val routes = listOf("192.168.1.20", "192.168.1.21").map { Address.read(it)!! }
        for (cancel in listOf(true, false)) {
            val workers = Executors.newSingleThreadExecutor()
            val go = CountDownLatch(1)
            workers.execute { check(go.await(5, SECONDS)) }
            val tried = mutableListOf<Address>()
            Dialer(loop, null, workers, lan = { address, _, _ ->
                tried.add(address)
                Stream().apply { reply.countDown() }
            }) { raw, _ -> raw as Stream }.use { dialer ->
                val call = Call(routes, 31877, ByteArray(32), ByteArray(32), hurry = true)
                val answers = mutableListOf<Answer>()
                val attempt = dialer.dial(call, {}, answers::add)
                if (cancel) attempt.cancel()
                go.countDown()
                workers.shutdown()
                assertTrue(workers.awaitTermination(5, SECONDS))
                while (queue.isNotEmpty()) queue.remove()()
                if (cancel) assertTrue(answers.isEmpty()) else (answers.single() as Answer.Open).socket.close()
                assertEquals(if (cancel) emptyList() else routes.take(1), tried)
            }
        }
    }

    @Test fun aFailedWriteDoesNotRevealThePairingNumber() {
        val home = Address.read("192.168.1.20")!!
        val stream = Stream()
        val workers = Executors.newSingleThreadExecutor()
        val failing = object : Line by stream {
            override fun write(bytes: ByteArray) { throw java.io.IOException("closed before the request") }
        }
        Dialer(loop, null, workers, lan = { _, _, _ -> stream }) { _, _ -> failing }.use { dialer ->
            var sent = false
            val answers = mutableListOf<Answer>()
            val call = Call(listOf(home), 31877, ByteArray(32), ByteArray(32), secret = "test", name = "Phone")
            dialer.dial(call, { sent = true }, answers::add)
            workers.shutdown()
            assertTrue(workers.awaitTermination(5, SECONDS))
            queue.forEach { it() }
            assertFalse("the request was never sent", sent)
            assertTrue(stream.closed)
            assertEquals(mapOf(home to Fault.DROPPED), (answers.single() as Answer.Failed).faults)
        }
    }

    @Test fun cancellingWhileClosingTheOtherRouteDoesNotSendAPairingRequest() {
        val routes = listOf("192.168.1.20", "192.168.1.21").map { Address.read(it)!! }
        val winner = Stream().apply { reply.countDown() }
        val winnerClosed = CountDownLatch(1)
        val first = object : Raw by winner {
            override fun close() {
                winner.close()
                winnerClosed.countDown()
            }
        }
        val other = Stream()
        val both = CountDownLatch(1)
        val closing = CountDownLatch(1)
        val resume = CountDownLatch(1)
        val slow = object : Raw by other {
            override fun close() {
                closing.countDown()
                check(resume.await(5, SECONDS))
                other.close()
            }
        }
        val workers = Executors.newFixedThreadPool(2)
        Dialer(loop, null, workers, lan = { address, _, _ -> if (address == routes.first()) first else slow }) { raw, _ ->
            if (raw === slow) {
                both.countDown()
                // Keep the worker busy so the asynchronous close cannot beat the write.
                check(winnerClosed.await(5, SECONDS))
                other
            } else {
                check(both.await(5, SECONDS))
                winner
            }
        }.use { dialer ->
            val call = Call(routes, 31877, ByteArray(32), ByteArray(32), secret = "test", name = "Phone", hurry = true)
            val attempt = dialer.dial(call, { fail() }, { fail() })
            assertTrue(closing.await(5, SECONDS))
            attempt.cancel()
            resume.countDown()
            workers.shutdown()
            assertTrue(workers.awaitTermination(5, SECONDS))
            queue.forEach { it() }
            assertEquals("cancelled before the request", 0, winner.output.size())
            assertTrue(winner.closed && other.closed)
        }
    }

    @Test fun onlyTheWinnerCanFinishWhenBothHandshakesSucceed() {
        val routes = listOf("100.64.0.1", "100.64.0.2").map { Address.read(it)!! }
        val streams = routes.associateWith { Stream() }
        val started = CountDownLatch(1)
        val net = object : Tailnet {
            override val usable = true
            override fun open(address: Address, port: Int, ms: Int): Raw {
                check(started.await(5, SECONDS))
                return streams.getValue(address)
            }
        }
        val workers = Executors.newFixedThreadPool(2)
        val both = CyclicBarrier(2)
        Dialer(loop, net, workers) { raw, _ ->
            both.await(5, SECONDS)
            raw as Stream
        }.use { dialer ->
            val call = Call(routes, 31877, ByteArray(32), ByteArray(32), secret = "test", name = "Phone", hurry = true) { started.countDown() }
            val answers = mutableListOf<Answer>()
            var sent = 0
            dialer.dial(call, { sent++ }, answers::add)
            while (queue.isNotEmpty()) queue.remove()()
            assertEquals("request the node on the loop", 0L, started.count)
            // Both workers were at the barrier. Only the loser can free a worker before the reply.
            workers.submit {}.get(5, SECONDS)
            if (sent == 0) queue.poll(3, SECONDS)?.invoke()
            assertEquals("show the number while the PC waits for approval", 1, sent)
            streams.values.forEach { it.reply.countDown() }
            workers.shutdown()
            assertTrue(workers.awaitTermination(5, SECONDS))
            queue.forEach { it() }
            assertEquals(1, sent)
            assertEquals(1, streams.values.count { it.output.size() > 0 })
            val opened = answers.single()
            assertTrue("only the winner answers: $opened", opened is Answer.Open)
            opened as Answer.Open
            assertEquals(listOf(opened.address), streams.filterValues { !it.closed }.keys.toList())
            opened.socket.close()
        }
    }
}
