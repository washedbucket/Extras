#include <ExtrasCascade.h>

void setup() {
  Serial.begin(115200);
  while (!Serial) {
  }
  const char *text = "cascade";
  uint8_t digest[32];
  extras_sha256(reinterpret_cast<const uint8_t *>(text), strlen(text), digest);
  for (uint8_t byte : digest) {
    if (byte < 16) Serial.print('0');
    Serial.print(byte, HEX);
  }
  Serial.println();
}

void loop() {}
