package com.sublogik.localcharts.link

import org.junit.Assert.*
import org.junit.Test

class PairingCodeTest {
    private val secret = PairingCode.write(ByteArray(32) { 7 })
    private val pin = PairingCode.write(ByteArray(32) { it.toByte() })
    private fun code(port: String = "31877", addresses: String = "192.168.1.20,100.101.102.103") =
        "LCP1.$secret.$pin.$port.$addresses"

    @Test fun readsWhatThePcShows() {
        val read = PairingCode.read("  ${code()}\n") as PairingCode.Read.Good
        assertEquals(secret, read.code.secret)
        assertArrayEquals(ByteArray(32) { it.toByte() }, read.code.pin)
        assertEquals(31877, read.code.port)
        assertEquals(listOf("192.168.1.20" to false, "100.101.102.103" to true),
            read.code.addresses.map { it.text to it.tailscale })
        val six = PairingCode.read(code(addresses = "fd12:3456::1,fd7a:115c:a1e0::5")) as PairingCode.Read.Good
        assertEquals(listOf("[fd12:3456::1]" to false, "[fd7a:115c:a1e0::5]" to true), six.code.addresses.map { it.host to it.tailscale })
    }

    @Test fun tellsOtherCodesFromDamagedAndNewerOnes() {
        for (text in listOf("", "https://example.com", "WIFI:S:home;;", "lcp1.$secret")) {
            assertEquals(text, PairingCode.Read.Foreign, PairingCode.read(text))
        }
        assertEquals(PairingCode.Read.Newer, PairingCode.read("LCP2.anything"))
        val nine = (1..9).joinToString(",") { "192.168.1.$it" }
        for (text in listOf(code().dropLast(40), code("80"), code("65536"), code("+31877"), code("031877"), code(addresses = ""),
            code(addresses = nine), code().replace(pin, pin.dropLast(1)), code().replace(secret, "$secret="), code() + "x".repeat(500))) {
            assertEquals(text, PairingCode.Read.Damaged, PairingCode.read(text))
        }
    }

    /** The code can come from anywhere. The key only ever goes to the home network or the tailnet. */
    @Test fun refusesAddressesOutsideTheHomeAndTheTailnet() {
        for (address in listOf("8.8.8.8", "127.0.0.1", "0.0.0.0", "169.254.1.1", "172.15.0.1", "172.32.0.1", "100.63.0.1",
            "100.128.0.1", "192.169.1.1", "224.0.0.1", "::1", "fe80::1", "2001:db8::1", "::ffff:192.168.1.1", "192.168.1.020",
            "192.168.1", "1921681.1", "0xc0.168.1.1", "pc.local", "fd00::1%wlan0", "fd00:::1", "fd00::1::2", "fd00")) {
            assertNull(address, Address.read(address))
            assertEquals(address, PairingCode.Read.Damaged, PairingCode.read(code(addresses = "192.168.1.2,$address")))
        }
        for (address in listOf("10.0.2.2", "172.16.0.1", "172.31.255.1", "192.168.0.1", "100.64.0.1", "100.127.1.1", "fd00::1", "fc00::")) {
            assertNotNull(address, Address.read(address))
        }
    }

    @Test fun showsTheSameNumberAsThePc() {
        // The pair that src/link/tests has too.
        assertEquals("479 496", PairingCode.checkHashed(ByteArray(32) { 1 }, ByteArray(32) { 2 }))
    }
}
