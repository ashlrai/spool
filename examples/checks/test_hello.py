import unittest

from hello import greet


class Hello(unittest.TestCase):
    def test_greet(self):
        self.assertEqual(greet(), "hello")
