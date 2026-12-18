package io.github.sonicated.swanndvrviewer

import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import android.content.Context
import io.github.sonicated.swanndvrviewer.core.SecretStoreException
import java.io.File
import java.security.KeyStore
import java.util.UUID
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class KeystoreSecretStoreTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val id = UUID.randomUUID().toString()
    private val directory = File(context.noBackupFilesDir, "credential-test-$id")
    private val alias = "credential-test-$id"
    private lateinit var store: KeystoreSecretStore
    private lateinit var keystore: KeyStore

    @Before
    fun setUp() {
        store = KeystoreSecretStore(context, directory, alias)
        keystore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    }

    @After
    fun tearDown() {
        keystore.deleteEntry(alias)
        directory.deleteRecursively()
    }

    @Test
    fun savesEncryptedPasswordsPerAccountAndDeletesThem() {
        val password = "test-password-with-unicode-\u00e9"
        store.set("alice@example", password)
        store.set("bob@example", "other-password")

        assertEquals(password, store.get("alice@example"))
        assertEquals("other-password", store.get("bob@example"))
        assertNull(keystore.getKey(alias, null).encoded)
        directory.listFiles()!!.forEach {
            assertFalse(it.readBytes().toString(Charsets.UTF_8).contains(password))
        }

        store.delete("alice@example")
        store.delete("alice@example")
        assertNull(store.get("alice@example"))
        assertEquals("other-password", store.get("bob@example"))
    }

    @Test
    fun missingKeyDiscardsCiphertextAndAllowsSavingAgain() {
        store.set("alice@example", "before")
        keystore.deleteEntry(alias)

        assertThrows(SecretStoreException.Unavailable::class.java) {
            store.get("alice@example")
        }
        assertArrayEquals(emptyArray<File>(), directory.listFiles())
        assertNull(store.get("alice@example"))
        store.set("alice@example", "after")
        assertEquals("after", store.get("alice@example"))
    }

    @Test
    fun tamperedCiphertextIsDiscarded() {
        store.set("alice@example", "password")
        val file = directory.listFiles()!!.single()
        val bytes = file.readBytes()
        bytes[bytes.lastIndex] = (bytes.last().toInt() xor 1).toByte()
        file.writeBytes(bytes)

        assertThrows(SecretStoreException.Unavailable::class.java) {
            store.get("alice@example")
        }
        assertNull(store.get("alice@example"))
    }
}
