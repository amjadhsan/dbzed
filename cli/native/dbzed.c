#include <mysql.h>
#include <Security/Security.h>
#include <CommonCrypto/CommonDigest.h>
#include <readpassphrase.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static const char keychain_service[] = "dev.dbzed.connections";

int dbzed_keychain_store(const char *account, const char *password) {
    return SecKeychainAddGenericPassword(
        NULL, sizeof(keychain_service) - 1, keychain_service, (UInt32)strlen(account), account,
        (UInt32)strlen(password), password, NULL);
}

int dbzed_keychain_read(const char *account, char *password, size_t capacity) {
    UInt32 length = 0;
    void *stored = NULL;
    OSStatus status = SecKeychainFindGenericPassword(
        NULL, sizeof(keychain_service) - 1, keychain_service, (UInt32)strlen(account), account,
        &length, &stored, NULL);
    if (status != errSecSuccess) return status;
    if (length >= capacity) {
        status = errSecBufferTooSmall;
    } else {
        memcpy(password, stored, length);
        password[length] = '\0';
    }
    SecKeychainItemFreeContent(NULL, stored);
    return status;
}

void dbzed_keychain_remove(const char *account) {
    SecKeychainItemRef item = NULL;
    OSStatus status = SecKeychainFindGenericPassword(
        NULL, sizeof(keychain_service) - 1, keychain_service, (UInt32)strlen(account), account,
        NULL, NULL, &item);
    if (status == errSecSuccess) {
        SecKeychainItemDelete(item);
        CFRelease(item);
    }
}

int dbzed_read_password(char *password, size_t capacity) {
    return readpassphrase("Password (blank for no password): ", password, capacity,
                          RPP_REQUIRE_TTY) != NULL;
}

void dbzed_path_digest(const unsigned char *path, uint32_t length, unsigned char *digest) {
    CC_SHA256(path, length, digest);
}

int dbzed_mysql_connect(MYSQL *connection, const char *host, unsigned int port,
                        const char *user, const char *database, const char *password,
                        const char *ca_path, const char *socket_path) {
    unsigned int protocol = socket_path != NULL ? MYSQL_PROTOCOL_SOCKET : MYSQL_PROTOCOL_TCP;
    unsigned int connect_timeout = 5;
    unsigned int local_infile = 0;
    enum mysql_ssl_mode ssl_mode = ca_path != NULL ? SSL_MODE_VERIFY_IDENTITY : SSL_MODE_DISABLED;
    if (mysql_options(connection, MYSQL_OPT_PROTOCOL, &protocol) ||
        mysql_options(connection, MYSQL_OPT_CONNECT_TIMEOUT, &connect_timeout) ||
        mysql_options(connection, MYSQL_OPT_LOCAL_INFILE, &local_infile) ||
        mysql_options(connection, MYSQL_SET_CHARSET_NAME, "utf8mb4") ||
        mysql_options(connection, MYSQL_OPT_SSL_MODE, &ssl_mode) ||
        (ca_path != NULL && mysql_options(connection, MYSQL_OPT_SSL_CA, ca_path))) {
        return 0;
    }
    // The Oracle client defaults to reconnect disabled. Leave it disabled.
    return mysql_real_connect(connection, host, user, password, database, port, socket_path,
                              CLIENT_MULTI_STATEMENTS | CLIENT_MULTI_RESULTS) != NULL;
}

const char *dbzed_mysql_column_name(MYSQL_RES *result, unsigned int index) {
    return mysql_fetch_field_direct(result, index)->name;
}
